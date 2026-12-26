use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;
use wasm_abi_core::model::AnalysisReport;
use wasm_abi_core::{
    AbiProfile, BoundaryScope, DiagnosticSeverity, InputKind, ModuleRole, SCHEMA_VERSION,
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("wasm-abi-ls crate must live directly under workspace root")
        .to_path_buf()
}

fn temp_dir_in_repo() -> tempfile::TempDir {
    let tmp_base = repo_root().join(".tmp");
    std::fs::create_dir_all(&tmp_base).expect(".tmp directory must be writable");
    tempfile::tempdir_in(&tmp_base).expect("tempdir in .tmp must succeed")
}

fn write_wasm(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("failed to write temporary wasm file");
    path
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("path must be valid UTF-8")
}

fn cli_cmd() -> Command {
    Command::cargo_bin("wasm-abi-ls").expect("wasm-abi-ls binary must build")
}

fn run_text(args: &[&str]) -> String {
    let output = cli_cmd()
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(output).expect("CLI stdout must be valid UTF-8")
}

fn run_json_bytes(args: &[&str]) -> Vec<u8> {
    cli_cmd()
        .args(args)
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone()
}

fn run_json(args: &[&str]) -> Value {
    let bytes = run_json_bytes(args);
    serde_json::from_slice(&bytes).expect("CLI --format json output must be valid JSON")
}

fn encode_uleb128(mut value: u32, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn decode_uleb128(bytes: &[u8], mut offset: usize) -> (u32, usize) {
    let mut result: u32 = 0;
    let mut shift: u32 = 0;
    loop {
        assert!(offset < bytes.len(), "unexpected EOF decoding ULEB128");
        let byte = bytes[offset];
        offset += 1;
        result |= u32::from(byte & 0x7f) << shift;
        if (byte & 0x80) == 0 {
            return (result, offset);
        }
        shift += 7;
    }
}

/// Encodes a Wasm `producers` custom section (raw section bytes without the 8-byte module header).
fn encode_producers_section(fields: &[(&str, &[(&str, &str)])]) -> Vec<u8> {
    let mut section = wasm_encoder::ProducersSection::new();
    for &(field_name, entries) in fields {
        let mut field = wasm_encoder::ProducersField::new();
        for &(name, version) in entries {
            field.value(name, version);
        }
        section.field(field_name, &field);
    }
    let mut module = wasm_encoder::Module::new();
    module.section(&section);
    module.finish()[8..].to_vec()
}

/// Encodes a Wasm `target_features` custom section (raw section bytes without the 8-byte header).
fn encode_target_features_section(features: &[(u8, &str)]) -> Vec<u8> {
    let mut payload = Vec::new();
    encode_uleb128(features.len() as u32, &mut payload);
    for &(prefix, name) in features {
        payload.push(prefix);
        encode_uleb128(name.len() as u32, &mut payload);
        payload.extend_from_slice(name.as_bytes());
    }
    let mut module = wasm_encoder::Module::new();
    module.section(&wasm_encoder::CustomSection {
        name: Cow::Borrowed("target_features"),
        data: Cow::Borrowed(&payload),
    });
    module.finish()[8..].to_vec()
}

/// Appends encoded custom section bytes to a standalone Core Wasm module binary.
fn append_sections_to_core_module(core_bytes: &[u8], extra_sections: &[u8]) -> Vec<u8> {
    assert!(
        core_bytes.len() >= 8 && &core_bytes[..4] == b"\x00asm",
        "expected valid Core Wasm module header"
    );
    let mut out = Vec::with_capacity(core_bytes.len() + extra_sections.len());
    out.extend_from_slice(core_bytes);
    out.extend_from_slice(extra_sections);
    out
}

/// Patches specified top-level Core module sections (`sec_id == 1`) inside a Component binary by
/// appending encoded custom section bytes to each targeted Core module.
fn patch_component_core_modules(component_bytes: &[u8], patches: &[(usize, Vec<u8>)]) -> Vec<u8> {
    assert!(
        component_bytes.len() >= 8 && &component_bytes[..8] == b"\x00asm\x0d\x00\x01\x00",
        "expected valid Wasm Component header"
    );
    let mut out = Vec::with_capacity(component_bytes.len() + 256);
    out.extend_from_slice(&component_bytes[..8]);

    let mut offset = 8usize;
    let mut core_index = 0usize;
    let mut matched = BTreeSet::new();

    while offset < component_bytes.len() {
        let sec_id = component_bytes[offset];
        offset += 1;
        let (sec_len, payload_start) = decode_uleb128(component_bytes, offset);
        let payload_end = payload_start + sec_len as usize;
        assert!(
            payload_end <= component_bytes.len(),
            "truncated component section while patching"
        );
        let mut payload = component_bytes[payload_start..payload_end].to_vec();
        offset = payload_end;

        if sec_id == 1 {
            for (target_idx, extra) in patches {
                if *target_idx == core_index {
                    payload.extend_from_slice(extra);
                    matched.insert(*target_idx);
                }
            }
            core_index += 1;
        }

        out.push(sec_id);
        encode_uleb128(payload.len() as u32, &mut out);
        out.extend_from_slice(&payload);
    }

    for (target_idx, _) in patches {
        assert!(
            matched.contains(target_idx),
            "core module index {target_idx} not found in component while patching"
        );
    }
    out
}

// =============================================================================
// Scenario 1: Preview 1 + adapter combination
// =============================================================================

#[test]
fn e2e_scenario_1_preview1_adapter_combination() {
    let raw_component = wat::parse_str(
        r#"
        (component
          (import "wasi:cli/stdout@0.2.0" (instance $stdout
            (export "write-via-stream" (func (param "data" string)))
          ))

          (alias export $stdout "write-via-stream" (func $stdout_write))

          (core module $shim
            (import "env" "stdout_write" (func $stdout_write (param i32 i32)))
            (func (export "fwd") (param i32 i32)
              local.get 0
              local.get 1
              call $stdout_write
            )
          )

          (core module $p1_adapter
            (import "env" "stdout_write" (func $stdout_write (param i32 i32)))
            (memory (export "memory") 1)

            (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
              i32.const 256
            )

            (func (export "fd_write") (param i32 i32 i32 i32) (result i32)
              local.get 1
              local.get 2
              call $stdout_write
              i32.const 0
            )
          )

          (core module $user_app
            (import "wasi_snapshot_preview1" "fd_write"
              (func $fd_write (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)

            (func (export "_start")
              i32.const 1
              i32.const 0
              i32.const 1
              i32.const 64
              call $fd_write
              drop
            )
          )

          (core module $canon_mem
            (memory (export "memory") 1)
            (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
              i32.const 512
            )
          )

          (core instance $mem_inst (instantiate $canon_mem))
          (core func $lower_stdout (canon lower (func $stdout_write)
            (memory (core memory $mem_inst "memory"))
            (realloc (core func $mem_inst "cabi_realloc"))
            string-encoding=utf8
          ))

          (core instance $shim_inst (instantiate $shim
            (with "env" (instance (export "stdout_write" (func $lower_stdout))))
          ))

          (core instance $adapter_inst (instantiate $p1_adapter
            (with "env" (instance (export "stdout_write" (func $shim_inst "fwd"))))
          ))

          (core instance $user_inst (instantiate $user_app
            (with "wasi_snapshot_preview1" (instance (export "fd_write" (func $adapter_inst "fd_write"))))
          ))

          (func (export "run") (canon lift (core func $user_inst "_start")))
        )
        "#,
    )
    .expect("valid P1 + adapter component WAT");

    // Patch core module[1] ($p1_adapter) with `wit-component:adapter` producer metadata.
    let adapter_producers = encode_producers_section(&[(
        "processed-by",
        &[("wit-component:adapter:command", "0.220.0")],
    )]);
    let component_bytes = patch_component_core_modules(&raw_component, &[(1, adapter_producers)]);

    let tmp = temp_dir_in_repo();
    let path = write_wasm(&tmp, "p1_adapter_combo.wasm", &component_bytes);
    let p = path_str(&path);

    // 1. Default text tree output: roles, producers, WIT interface, logical WIT relations, no diagnostics
    let default_text = run_text(&[p, "--color", "never"]);
    assert!(default_text.contains("Component ("));
    assert!(default_text.contains("4 core modules"));
    assert!(default_text.contains("[role: adapter"));
    assert!(default_text.contains("[role: shim]"));
    assert!(default_text.contains("[role: user]"));
    assert!(default_text.contains("wit-component:adapter:command=0.220.0"));
    assert!(default_text.contains("wasi:cli/stdout@0.2.0"));
    assert!(default_text.contains("Logical WIT relations"));
    assert!(
        !default_text.contains("Diagnostics"),
        "clean P1 + adapter component must not emit false-positive diagnostics:\n{default_text}"
    );

    // 2. --wiring expands inter-module wiring graph
    let wiring_text = run_text(&[p, "--wiring", "--color", "never"]);
    assert!(wiring_text.contains("Wiring:"));
    assert!(wiring_text.contains("wasi_snapshot_preview1::fd_write <- core-export"));
    assert!(wiring_text.contains("wasi:cli/stdout@0.2.0#write-via-stream"));

    // 3. --hide-shims --hide-adapters collapses auxiliary modules and retains user app
    let hidden_text = run_text(&[p, "--hide-shims", "--hide-adapters", "--color", "never"]);
    assert!(hidden_text.contains("Filter:"));
    assert!(hidden_text.contains("hidden"));
    assert!(hidden_text.contains("adapter"));
    assert!(hidden_text.contains("shim"));
    assert!(hidden_text.contains("\"user_app\""));
    assert!(!hidden_text.contains("[role: shim]"));
    assert!(!hidden_text.contains("[role: adapter"));

    let hidden_json = run_json(&[p, "--hide-shims", "--hide-adapters"]);
    assert!(hidden_json["filter"]["hidden_shims"].as_u64().unwrap() >= 1);
    assert_eq!(hidden_json["filter"]["hidden_adapters"], 1);
    assert_eq!(hidden_json["filter"]["matched_core_modules"], 1);
    let remaining = hidden_json["root_component"]["core_modules"]
        .as_array()
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["name"], "user_app");
    assert_eq!(remaining[0]["role"]["role"], "user");

    // Combined with --interface still traces logical WIT relation to user app
    let hidden_iface_json = run_json(&[
        p,
        "--hide-shims",
        "--hide-adapters",
        "--interface",
        "wasi:cli/stdout",
    ]);
    assert_eq!(hidden_iface_json["filter"]["matched_core_modules"], 1);
    assert_eq!(
        hidden_iface_json["root_component"]["core_modules"][0]["name"],
        "user_app"
    );

    // 4. --abi wasi-preview1 filters specifically to the P1 user module
    let abi_json = run_json(&[p, "--abi", "wasi-preview1"]);
    assert_eq!(abi_json["filter"]["abi"], "wasi-preview1");
    assert_eq!(abi_json["filter"]["matched_core_modules"], 1);
    assert_eq!(
        abi_json["root_component"]["core_modules"][0]["name"],
        "user_app"
    );

    // 5. --format json round-trip & schema verification
    let raw_json = run_json_bytes(&[p]);
    let report: AnalysisReport =
        serde_json::from_slice(&raw_json).expect("JSON output must round-trip into AnalysisReport");
    assert_eq!(report.schema_version, SCHEMA_VERSION);
    assert_eq!(report.input_kind, InputKind::Component);
    assert_eq!(report.summary.core_module_count, 4);
    assert_eq!(report.summary.diagnostic_count, 0);
    assert!(report.diagnostics.is_empty());

    let root = report
        .root_component
        .as_ref()
        .expect("root_component must exist");
    assert!(
        !root.logical_wit_relations.is_empty(),
        "logical_wit_relations must trace user_app -> adapter -> shim -> wasi:cli/stdout"
    );
    assert!(root.logical_wit_relations.iter().any(|rel| {
        rel.user_module_path == "module[2]"
            && rel.interface_id == "wasi:cli/stdout@0.2.0"
            && rel.via_roles.contains(&ModuleRole::Adapter)
    }));
    let adapter_mod = &root.core_modules[1];
    let adapter_role = adapter_mod.role.as_ref().expect("adapter role must be set");
    assert_eq!(adapter_role.role, ModuleRole::Adapter);
    assert!(
        adapter_role
            .evidence
            .iter()
            .any(|ev| ev.signal == "producers-adapter-metadata")
    );
    assert!(
        root.core_modules[2]
            .abi_profiles
            .contains(&AbiProfile::WasiPreview1)
    );

    // 6. --diagnostics reports zero false-positive diagnostics
    cli_cmd()
        .args([p, "--diagnostics", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Diagnostics: none"));

    let diag_json = run_json(&[p, "--diagnostics"]);
    assert_eq!(diag_json["summary"]["diagnostic_count"], 0);
    assert_eq!(diag_json["diagnostics"].as_array().unwrap().len(), 0);
    assert!(diag_json.get("root_component").is_none());
}

// =============================================================================
// Scenario 2: Multi-module composed component (WAC-style socket + plug)
// =============================================================================

#[test]
fn e2e_scenario_2_multi_module_composed_component() {
    let component_bytes = wat::parse_str(
        r#"
        (component
          (component $plug
            (core module $math
              (func (export "add") (param i32 i32) (result i32)
                local.get 0
                local.get 1
                i32.add
              )
            )
            (core instance $m (instantiate $math))
            (func $add (param "a" s32) (param "b" s32) (result s32)
              (canon lift (core func $m "add"))
            )
            (instance $ops (export "add" (func $add)))
            (export "acme:math/ops@0.1.0" (instance $ops))
          )

          (component $socket
            (import "acme:math/ops@0.1.0" (instance $ops
              (export "add" (func (param "a" s32) (param "b" s32) (result s32)))
            ))
            (alias export $ops "add" (func $ops_add))
            (core func $lower_add (canon lower (func $ops_add)))

            (core module $app
              (import "acme:math/ops@0.1.0" "add" (func $add (param i32 i32) (result i32)))
              (func (export "run") (result i32)
                i32.const 20
                i32.const 22
                call $add
              )
            )
            (core instance $a (instantiate $app
              (with "acme:math/ops@0.1.0" (instance
                (export "add" (func $lower_add))
              ))
            ))
            (func $run (result s32)
              (canon lift (core func $a "run"))
            )
            (instance $run_inst (export "run" (func $run)))
            (export "acme:app/run@0.1.0" (instance $run_inst))
          )

          (instance $plug_inst (instantiate $plug))
          (alias export $plug_inst "acme:math/ops@0.1.0" (instance $wired_ops))
          (instance $socket_inst (instantiate $socket
            (with "acme:math/ops@0.1.0" (instance $wired_ops))
          ))
          (alias export $socket_inst "acme:app/run@0.1.0" (instance $host_run))
          (export "acme:app/run@0.1.0" (instance $host_run))
        )
        "#,
    )
    .expect("valid WAC-style composed component WAT");

    let tmp = temp_dir_in_repo();
    let path = write_wasm(&tmp, "wac_composed.wasm", &component_bytes);
    let p = path_str(&path);

    // 1. Default text + --wiring shows host vs internal boundary scopes and component composition
    let wiring_text = run_text(&[p, "--wiring", "--color", "never"]);
    assert!(wiring_text.contains("2 core modules, 2 nested components"));
    assert!(wiring_text.contains("acme:app/run@0.1.0"));
    assert!(wiring_text.contains("[host]"));
    assert!(wiring_text.contains("acme:math/ops@0.1.0"));
    assert!(wiring_text.contains("[internal]"));
    assert!(wiring_text.contains("Wiring:"));
    assert!(wiring_text.contains("comp-instance"));
    assert!(!wiring_text.contains("Diagnostics"));

    // 2. --interface filtering on internal interface matches both plug ($math) and socket ($app)
    let internal_json = run_json(&[p, "--interface", "acme:math/ops"]);
    assert_eq!(internal_json["filter"]["interface"], "acme:math/ops");
    assert_eq!(internal_json["summary"]["core_module_count"], 2);

    // 3. --interface filtering on host interface matches only socket ($app) and prunes plug
    let host_json = run_json(&[p, "--interface", "acme:app/run"]);
    assert_eq!(host_json["filter"]["interface"], "acme:app/run");
    assert_eq!(host_json["summary"]["core_module_count"], 1);
    assert_eq!(host_json["summary"]["nested_component_count"], 1);
    assert_eq!(
        host_json["root_component"]["nested_components"][0]["core_modules"][0]["name"],
        "app"
    );

    // 4. --format json round-trip & boundary scope verification
    let raw_json = run_json_bytes(&[p]);
    let report: AnalysisReport =
        serde_json::from_slice(&raw_json).expect("JSON output must round-trip into AnalysisReport");
    assert_eq!(report.schema_version, SCHEMA_VERSION);
    assert_eq!(report.input_kind, InputKind::Component);
    assert_eq!(report.summary.core_module_count, 2);
    assert_eq!(report.summary.nested_component_count, 2);
    assert!(report.diagnostics.is_empty());

    let root = report.root_component.as_ref().unwrap();
    assert!(
        root.wit_interfaces
            .iter()
            .any(|i| i.id.raw == "acme:app/run@0.1.0" && i.scope == BoundaryScope::Host),
        "root export acme:app/run@0.1.0 must have host boundary scope"
    );
    let plug = &root.nested_components[0];
    assert!(
        plug.wit_interfaces
            .iter()
            .any(|i| i.id.raw == "acme:math/ops@0.1.0" && i.scope == BoundaryScope::Internal),
        "plug export acme:math/ops@0.1.0 must have internal boundary scope"
    );
    let socket = &root.nested_components[1];
    assert!(
        socket
            .wit_interfaces
            .iter()
            .any(|i| i.id.raw == "acme:math/ops@0.1.0" && i.scope == BoundaryScope::Internal),
        "socket import acme:math/ops@0.1.0 must have internal boundary scope"
    );
    assert!(
        socket
            .wit_interfaces
            .iter()
            .any(|i| i.id.raw == "acme:app/run@0.1.0" && i.scope == BoundaryScope::Host),
        "socket re-exported acme:app/run@0.1.0 must have host boundary scope"
    );

    // 5. Zero false-positive diagnostics
    cli_cmd()
        .args([p, "--diagnostics", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Diagnostics: none"));
}

// =============================================================================
// Scenario 3: Nested component & multi-instantiation
// =============================================================================

#[test]
fn e2e_scenario_3_nested_component_and_multi_instantiation() {
    let component_bytes = wat::parse_str(
        r#"
        (component
          (core module $worker
            (func (export "id") (result i32)
              i32.const 7
            )
          )

          (core instance $w1 (instantiate $worker))
          (core instance $w2 (instantiate $worker))

          (component $nested
            (core module $inner
              (func (export "answer") (result i32)
                i32.const 42
              )
            )
            (core instance $inner_inst (instantiate $inner))
            (func (export "answer") (result s32)
              (canon lift (core func $inner_inst "answer"))
            )
          )

          (instance $nested_inst (instantiate $nested))

          (func (export "first") (result s32)
            (canon lift (core func $w1 "id"))
          )
          (func (export "second") (result s32)
            (canon lift (core func $w2 "id"))
          )
          (export "nested" (instance $nested_inst))
        )
        "#,
    )
    .expect("valid nested multi-instantiation component WAT");

    let tmp = temp_dir_in_repo();
    let path = write_wasm(&tmp, "nested_multi_inst.wasm", &component_bytes);
    let p = path_str(&path);

    // 1. Default tree hierarchy + multi-instantiation flag
    let tree_text = run_text(&[p, "--color", "never"]);
    assert!(tree_text.contains("2 core modules, 1 nested component"));
    assert!(tree_text.contains("[multi-instantiation]"));
    assert!(tree_text.contains("module[0] \"worker\""));
    assert!(tree_text.contains("component[0]"));
    assert!(tree_text.contains("component[0]/module[0] \"inner\""));

    // 2. --wiring shows 2x instantiated core instances and nested component instance
    let wiring_text = run_text(&[p, "--wiring", "--color", "never"]);
    assert!(wiring_text.contains("Wiring:"));
    assert!(wiring_text.contains("(2x instantiated)"));
    assert!(wiring_text.contains("comp-instance"));

    // 3. --section-summary shows section sizes without verbose export expansion
    let summary_text = run_text(&[p, "--section-summary", "--color", "never"]);
    assert!(summary_text.contains("Section summary ("));
    assert!(summary_text.contains("bytes total):"));
    assert!(summary_text.contains("- core-module:"));
    assert!(summary_text.contains("- component:"));
    assert!(!summary_text.contains("Exports ("));

    // 4. --module filtering by nested path and by root module name
    let nested_only = run_json(&[p, "--module", "component[0]/module[0]"]);
    assert_eq!(nested_only["filter"]["module"], "component[0]/module[0]");
    assert_eq!(nested_only["summary"]["core_module_count"], 1);
    assert_eq!(nested_only["summary"]["nested_component_count"], 1);
    assert_eq!(
        nested_only["root_component"]["core_modules"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        nested_only["root_component"]["nested_components"][0]["core_modules"][0]["path"],
        "component[0]/module[0]"
    );

    let root_only = run_json(&[p, "--module", "worker"]);
    assert_eq!(root_only["summary"]["core_module_count"], 1);
    assert_eq!(root_only["summary"]["nested_component_count"], 0);
    assert_eq!(
        root_only["root_component"]["core_modules"][0]["name"],
        "worker"
    );

    // 5. JSON schema & has_multi_instantiation verification
    let raw_json = run_json_bytes(&[p]);
    let report: AnalysisReport =
        serde_json::from_slice(&raw_json).expect("JSON output must round-trip into AnalysisReport");
    assert!(report.summary.has_multi_instantiation);
    assert_eq!(report.summary.nested_component_count, 1);
    assert_eq!(report.summary.core_module_count, 2);
    assert!(
        report
            .root_component
            .as_ref()
            .unwrap()
            .wiring
            .has_multi_instantiation
    );
    assert!(report.diagnostics.is_empty());
}

// =============================================================================
// Scenario 4: Standalone Core Wasm (low-level reactor, mixed ABI filter, stripped)
// =============================================================================

#[test]
fn e2e_scenario_4_standalone_core_wasm() {
    let tmp = temp_dir_in_repo();

    // (a) Reactor + memory64 + multi-memory + LLVM stack/allocator + producers + target_features
    let reactor_wat = wat::parse_str(
        r#"
        (module $reactor_lowlevel
          (memory $mem32 (export "memory") 1 4)
          (memory $mem64 (export "memory64") i64 1 2)

          (table (export "__indirect_function_table") 4 funcref)

          (global (export "__stack_pointer") (mut i32) (i32.const 65536))
          (global (export "__data_end") i32 (i32.const 1024))
          (global (export "__heap_base") i32 (i32.const 2048))

          (func (export "_initialize")
            i32.const 0
            i32.const 0
            i32.const 16
            memory.fill $mem32
          )

          (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
            i32.const 2048
          )

          (func (export "simd_zero") (result v128)
            v128.const i32x4 0 0 0 0
          )
        )
        "#,
    )
    .expect("valid reactor low-level WAT");

    let mut reactor_extra = encode_producers_section(&[
        ("language", &[("Rust", "1.88.0")]),
        ("processed-by", &[("rustc", "1.88.0")]),
    ]);
    reactor_extra.extend_from_slice(&encode_target_features_section(&[
        (b'+', "bulk-memory"),
        (b'+', "memory64"),
        (b'+', "multi-memory"),
        (b'+', "simd128"),
    ]));
    let reactor_bytes = append_sections_to_core_module(&reactor_wat, &reactor_extra);
    let reactor_path = write_wasm(&tmp, "reactor_lowlevel.wasm", &reactor_bytes);
    let rp = path_str(&reactor_path);

    let reactor_text = run_text(&[rp, "--color", "never"]);
    assert!(reactor_text.contains("Core Module"));
    assert!(reactor_text.contains("[memory64, multi-memory]"));
    assert!(reactor_text.contains("exec: reactor"));
    assert!(reactor_text.contains("Producers:"));
    assert!(reactor_text.contains("language: Rust=1.88.0"));
    assert!(reactor_text.contains("processed-by: rustc=1.88.0"));
    assert!(reactor_text.contains("Target features:"));
    assert!(reactor_text.contains("+simd128"));
    assert!(reactor_text.contains("+memory64"));
    assert!(reactor_text.contains("Observed features:"));
    assert!(reactor_text.contains("Memory (2):"));
    assert!(reactor_text.contains("mem[0] memory32 1..4 (defined, export: memory)"));
    assert!(reactor_text.contains("mem[1] memory64 1..2 (defined, export: memory64)"));
    assert!(reactor_text.contains("Low-level symbols:"));
    assert!(reactor_text.contains("__stack_pointer"));
    assert!(reactor_text.contains("__data_end"));
    assert!(reactor_text.contains("__heap_base"));
    assert!(reactor_text.contains("cabi_realloc"));
    assert!(reactor_text.contains("Lifecycle:"));
    assert!(reactor_text.contains("_initialize"));
    assert!(reactor_text.contains("indirect-table (4.. funcref)"));
    assert!(!reactor_text.contains("Diagnostics"));

    let reactor_report: AnalysisReport =
        serde_json::from_slice(&run_json_bytes(&[rp])).expect("reactor JSON round-trip");
    assert_eq!(reactor_report.input_kind, InputKind::CoreModule);
    assert!(reactor_report.summary.has_memory64);
    assert!(reactor_report.summary.has_multi_memory);
    assert!(reactor_report.diagnostics.is_empty());
    let cm = reactor_report.core_module.as_ref().unwrap();
    assert_eq!(cm.low_level_abi.memory.count, 2);
    assert!(cm.low_level_abi.memory.has_memory32);
    assert!(cm.low_level_abi.memory.has_memory64);
    assert!(cm.low_level_abi.lifecycle.has_reactor_init);
    assert!(cm.low_level_abi.lifecycle.has_indirect_function_table);
    let sym_names: BTreeSet<&str> = cm
        .low_level_abi
        .stack_allocator
        .symbols
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    for expected_sym in [
        "__stack_pointer",
        "__data_end",
        "__heap_base",
        "cabi_realloc",
    ] {
        assert!(
            sym_names.contains(expected_sym),
            "missing low-level symbol `{expected_sym}` in {sym_names:?}"
        );
    }
    assert_eq!(cm.declared_target_features.len(), 4);
    assert!(cm.observed_features.iter().any(|f| f == "simd128"));
    assert!(cm.observed_features.iter().any(|f| f == "bulk-memory"));
    assert!(cm.observed_features.iter().any(|f| f == "memory64"));
    assert!(cm.observed_features.iter().any(|f| f == "multi-memory"));

    // (b) Mixed ABI profiles with --abi filtering & exit code 4 on unmatched --abi
    let mixed_abi_bytes = wat::parse_str(
        r#"
        (module $mixed_abi
          (import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32)))
          (import "env" "emscripten_notify_memory_growth" (func (param i32)))
          (import "__wbindgen_placeholder__" "__wbg_log" (func (param i32 i32)))
          (memory (export "memory") 1)
          (func (export "_start") nop)
          (func (export "__wbindgen_malloc") (param i32 i32) (result i32) i32.const 0)
          (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
        )
        "#,
    )
    .expect("valid mixed-ABI core WAT");
    let mixed_path = write_wasm(&tmp, "mixed_abi.wasm", &mixed_abi_bytes);
    let mp = path_str(&mixed_path);

    for profile in [
        "wasi-preview1",
        "emscripten",
        "wasm-bindgen",
        "canonical-abi",
    ] {
        let json = run_json(&[mp, "--abi", profile]);
        assert_eq!(json["filter"]["abi"], profile);
        assert_eq!(json["filter"]["matched_core_modules"], 1);
    }

    let unmatched = cli_cmd()
        .args([mp, "--abi", "custom-core"])
        .output()
        .expect("CLI must execute");
    assert_eq!(
        unmatched.status.code(),
        Some(4),
        "unmatched --abi must exit with code 4"
    );
    assert!(
        String::from_utf8_lossy(&unmatched.stderr).contains("--abi 'custom-core'"),
        "stderr must mention unmatched --abi filter"
    );

    // (c) Stripped Core module (no custom sections, SIMD + bulk-memory ops)
    let stripped_bytes = wat::parse_str(
        r#"
        (module
          (memory (export "memory") 1)
          (func (export "fill_and_simd") (result i32)
            i32.const 0
            i32.const 0
            i32.const 16
            memory.fill
            v128.const i32x4 1 2 3 4
            i32x4.extract_lane 0
          )
        )
        "#,
    )
    .expect("valid stripped core WAT");
    let stripped_path = write_wasm(&tmp, "stripped_core.wasm", &stripped_bytes);
    let sp = path_str(&stripped_path);

    let stripped_text = run_text(&[sp, "--color", "never"]);
    assert!(stripped_text.contains("Target features: none"));
    assert!(stripped_text.contains("Observed features: bulk-memory, simd128"));
    assert!(!stripped_text.contains("Producers:"));
    assert!(!stripped_text.contains("Diagnostics"));

    let stripped_json = run_json(&[sp]);
    assert!(
        stripped_json["core_module"]
            .get("declared_target_features")
            .is_none(),
        "stripped module must omit empty declared_target_features in JSON"
    );
    assert_eq!(
        stripped_json["core_module"]["observed_features"],
        serde_json::json!(["bulk-memory", "simd128"])
    );
    assert_eq!(stripped_json["summary"]["diagnostic_count"], 0);
}

// =============================================================================
// Scenario 5: ABI mismatch components — ALL 9 diagnostic codes end-to-end
// =============================================================================

#[test]
fn e2e_scenario_5_abi_mismatch_all_nine_diagnostics() {
    // Construct a single valid Component binary that triggers ALL 9 diagnostic codes:
    //   Errors (3):   ABI001, FEAT001, MEM001
    //   Warnings (6): ABI002, ABI003, ADAPT001, ADAPT002, MEM002, WASI001
    let raw_component = wat::parse_str(
        r#"
        (component
          ;; WASI001: same package wasi:io with distinct semver versions (@0.2.0 vs @0.2.2)
          (import "wasi:io/streams@0.2.0" (instance $streams
            (export "write" (func (param "len" u32)))
          ))
          (import "wasi:io/poll@0.2.2" (instance $poll
            (export "poll" (func))
          ))

          ;; ADAPT001: unadapted Preview 1 interface leaked on Component boundary
          (import "wasi-snapshot-preview1" (instance $leaked_p1
            (export "fd-write" (func (param "fd" s32) (result s32)))
          ))

          ;; Core module[0]: memory32 non-shared + bad cabi_realloc (ABI001) + orphan cabi_post_* (ABI003)
          ;; + mixed string-encoding=utf8 & utf16 (ABI002)
          (core module $cabi_bad
            (memory (export "memory") 1 4)
            (func (export "cabi_realloc") (param i32 i32) (result i32)
              i32.const 0
            )
            (func (export "ok_realloc") (param i32 i32 i32 i32) (result i32)
              i32.const 0
            )
            (func (export "str_utf8") (result i32)
              i32.const 0
            )
            (func (export "str_utf16") (result i32)
              i32.const 0
            )
            (func (export "cabi_post_orphan") (param i32)
              nop
            )
          )

          ;; Core module[1]: memory64 (triggers MEM001 against module[0]'s memory32)
          (core module $mem64_mod
            (memory (export "memory") i64 1 4)
            (func (export "ping64") (result i32)
              i32.const 64
            )
          )

          ;; Core module[2]: shared memory (triggers MEM002 against non-shared) + SIMD ops
          ;; patched with target_features `-simd128` (triggers FEAT001)
          (core module $shared_simd_mod
            (memory (export "memory") 1 4 shared)
            (func (export "simd_op") (result i32)
              v128.const i32x4 1 2 3 4
              i32x4.extract_lane 0
            )
          )

          ;; Core module[3] & module[4]: duplicate & unused P1 adapters (patched with producers)
          ;; triggers ADAPT002 (both unused and duplicate)
          (core module $adapter_unused_1
            (func (export "fd_write") (param i32) (result i32)
              i32.const 0
            )
          )
          (core module $adapter_unused_2
            (func (export "fd_write") (param i32) (result i32)
              i32.const 0
            )
          )

          (core instance $i0 (instantiate $cabi_bad))
          (core instance $i1 (instantiate $mem64_mod))
          (core instance $i2 (instantiate $shared_simd_mod))
          (core instance $a1 (instantiate $adapter_unused_1))
          (core instance $a2 (instantiate $adapter_unused_2))

          (func (export "str-utf8") (result string)
            (canon lift (core func $i0 "str_utf8")
              (memory (core memory $i0 "memory"))
              (realloc (core func $i0 "ok_realloc"))
              string-encoding=utf8
            )
          )
          (func (export "str-utf16") (result string)
            (canon lift (core func $i0 "str_utf16")
              (memory (core memory $i0 "memory"))
              (realloc (core func $i0 "ok_realloc"))
              string-encoding=utf16
            )
          )
          (func (export "ping64") (result s32)
            (canon lift (core func $i1 "ping64"))
          )
          (func (export "simd-op") (result s32)
            (canon lift (core func $i2 "simd_op"))
          )
        )
        "#,
    )
    .expect("valid compound diagnostic component WAT");

    let disallow_simd = encode_target_features_section(&[(b'-', "simd128"), (b'+', "atomics")]);
    let adapter_prod =
        encode_producers_section(&[("processed-by", &[("wit-component:adapter", "0.1.0")])]);

    let component_bytes = patch_component_core_modules(
        &raw_component,
        &[
            (2, disallow_simd),
            (3, adapter_prod.clone()),
            (4, adapter_prod),
        ],
    );

    let tmp = temp_dir_in_repo();
    let path = write_wasm(&tmp, "all_nine_diagnostics.wasm", &component_bytes);
    let p = path_str(&path);

    let expected_all_nine = [
        "ABI001", "ABI002", "ABI003", "WASI001", "MEM001", "MEM002", "FEAT001", "ADAPT001",
        "ADAPT002",
    ];

    // 1. --diagnostics text mode (non-TTY auto color -> ANSI-free)
    let diag_text_run1 = cli_cmd()
        .env_remove("NO_COLOR")
        .args([p, "--diagnostics"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[").not())
        .stdout(predicate::str::contains("Diagnostics ("))
        .stdout(predicate::str::contains("evidence:"))
        .stdout(predicate::str::contains("ABI:").not())
        .get_output()
        .stdout
        .clone();
    let diag_text_str = String::from_utf8(diag_text_run1.clone()).expect("UTF-8");
    for code in expected_all_nine {
        assert!(
            diag_text_str.contains(code),
            "expected diagnostic code `{code}` in --diagnostics output:\n{diag_text_str}"
        );
    }

    // NO_COLOR=1 explicitly suppresses ANSI escapes in default auto mode
    cli_cmd()
        .env("NO_COLOR", "1")
        .args([p, "--diagnostics", "--color", "auto"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[").not())
        .stdout(predicate::str::contains("[error] ABI001"));

    // --color always emits ANSI escapes
    cli_cmd()
        .env("NO_COLOR", "1")
        .args([p, "--diagnostics", "--color", "always"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[31m[error]\x1b[0m"))
        .stdout(predicate::str::contains("\x1b[33m[warning]\x1b[0m"));

    // 2. Deterministic output across repeated runs (text + JSON)
    let diag_text_run2 = cli_cmd()
        .env_remove("NO_COLOR")
        .args([p, "--diagnostics"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        diag_text_run1, diag_text_run2,
        "--diagnostics text output must be byte-for-byte deterministic"
    );

    // 3. Full --format json round-trip & deterministic diagnostic ordering
    let full_json_run1 = run_json_bytes(&[p]);
    let full_json_run2 = run_json_bytes(&[p]);
    assert_eq!(
        full_json_run1, full_json_run2,
        "--format json output must be byte-for-byte deterministic"
    );

    let report: AnalysisReport =
        serde_json::from_slice(&full_json_run1).expect("full JSON must deserialize");
    assert!(report.root_component.is_some());
    assert_eq!(report.summary.error_count, 3);
    assert!(report.summary.warning_count >= 6);
    assert_eq!(report.summary.info_count, 0);
    assert_eq!(report.summary.diagnostic_count, report.diagnostics.len());

    let present_codes: BTreeSet<&str> =
        report.diagnostics.iter().map(|d| d.code.as_str()).collect();
    for code in expected_all_nine {
        assert!(
            present_codes.contains(code),
            "missing diagnostic code `{code}` in JSON diagnostics: {present_codes:?}"
        );
    }

    // Verify strict deterministic ordering: Error < Warning < Info, then by code, scope, message
    for pair in report.diagnostics.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        let ord = a
            .severity
            .cmp(&b.severity)
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.scope.cmp(&b.scope))
            .then_with(|| a.message.cmp(&b.message));
        assert!(
            ord.is_le(),
            "diagnostics out of deterministic order: {a:?} before {b:?}"
        );
    }
    let error_codes: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .map(|d| d.code.as_str())
        .collect();
    assert_eq!(error_codes, vec!["ABI001", "FEAT001", "MEM001"]);

    // 4. --diagnostics --format json focused envelope (omits root_component)
    let focused_json = run_json(&[p, "--diagnostics"]);
    assert_eq!(focused_json["schema_version"], SCHEMA_VERSION);
    assert_eq!(focused_json["input_kind"], "component");
    assert!(focused_json.get("root_component").is_none());
    assert!(focused_json.get("core_module").is_none());
    assert_eq!(
        focused_json["diagnostics"].as_array().unwrap().len(),
        report.diagnostics.len()
    );

    // 5. --only-warnings text and JSON
    cli_cmd()
        .args([p, "--diagnostics", "--only-warnings", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Filter: only-warnings"))
        .stdout(predicate::str::contains("[error] ABI001"))
        .stdout(predicate::str::contains("[warning] WASI001"));

    let warn_json = run_json(&[p, "--diagnostics", "--only-warnings"]);
    assert_eq!(warn_json["filter"]["only_warnings"], true);
    assert_eq!(warn_json["filter"]["hidden_info_diagnostics"], 0);
    assert_eq!(
        warn_json["diagnostics"].as_array().unwrap().len(),
        report.diagnostics.len()
    );
    for diag in warn_json["diagnostics"].as_array().unwrap() {
        assert_ne!(diag["severity"], "info");
    }
}

// =============================================================================
// Scenario 6: --help options coverage & exit codes (0, 1, 2, 3, 4)
// =============================================================================

#[test]
fn e2e_cli_help_options_and_exit_codes() {
    // 1. --help lists every Phase 1–3 CLI option
    let help_text = run_text(&["--help"]);
    for flag in [
        "--format",
        "--verbose",
        "--module",
        "--color",
        "--hide-shims",
        "--hide-adapters",
        "--wiring",
        "--interface",
        "--diagnostics",
        "--only-warnings",
        "--abi",
        "--section-summary",
    ] {
        assert!(
            help_text.contains(flag),
            "expected `{flag}` in `wasm-abi-ls --help` output:\n{help_text}"
        );
    }

    let tmp = temp_dir_in_repo();
    let valid_bytes = wat::parse_str(r#"(module (func (export "f")))"#).expect("valid wat");
    let valid_path = write_wasm(&tmp, "ok.wasm", &valid_bytes);
    let bad_magic_path = write_wasm(&tmp, "bad_magic.wasm", b"not a wasm file");

    let valid_comp = wat::parse_str(
        r#"
        (component
          (core module $m (func (export "f")))
          (core instance $i (instantiate $m))
          (func (export "f") (canon lift (core func $i "f")))
        )
        "#,
    )
    .expect("valid component wat");
    let truncated_path = write_wasm(&tmp, "truncated.wasm", &valid_comp[..20]);
    let missing_path = tmp.path().join("does_not_exist.wasm");

    // Exit code 0: success
    let exit_0 = cli_cmd()
        .args([path_str(&valid_path), "--color", "never"])
        .output()
        .expect("run exit 0");
    assert_eq!(exit_0.status.code(), Some(0));

    // Exit code 1: I/O error
    let exit_1 = cli_cmd()
        .arg(path_str(&missing_path))
        .output()
        .expect("run exit 1");
    assert_eq!(exit_1.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&exit_1.stderr).contains("[io]"));

    // Exit code 2: clap CLI usage error
    let exit_2_flag = cli_cmd()
        .args([path_str(&valid_path), "--definitely-unknown-flag"])
        .output()
        .expect("run exit 2 unknown flag");
    assert_eq!(exit_2_flag.status.code(), Some(2));

    let exit_2_val = cli_cmd()
        .args([path_str(&valid_path), "--abi", "invalid-profile"])
        .output()
        .expect("run exit 2 invalid value");
    assert_eq!(exit_2_val.status.code(), Some(2));

    // Exit code 3: parse error (bad magic + truncated component)
    let exit_3_magic = cli_cmd()
        .arg(path_str(&bad_magic_path))
        .output()
        .expect("run exit 3 bad magic");
    assert_eq!(exit_3_magic.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&exit_3_magic.stderr).contains("invalid_magic"));

    let exit_3_eof = cli_cmd()
        .arg(path_str(&truncated_path))
        .output()
        .expect("run exit 3 truncated");
    assert_eq!(exit_3_eof.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&exit_3_eof.stderr).contains("unexpected_eof"));

    // Exit code 4: no-match filter error (--module, --interface, --abi)
    let exit_4_mod = cli_cmd()
        .args([path_str(&valid_path), "--module", "missing_module"])
        .output()
        .expect("run exit 4 module");
    assert_eq!(exit_4_mod.status.code(), Some(4));

    let exit_4_iface = cli_cmd()
        .args([path_str(&valid_path), "--interface", "no:such/interface"])
        .output()
        .expect("run exit 4 interface");
    assert_eq!(exit_4_iface.status.code(), Some(4));

    let exit_4_abi = cli_cmd()
        .args([path_str(&valid_path), "--abi", "emscripten"])
        .output()
        .expect("run exit 4 abi");
    assert_eq!(exit_4_abi.status.code(), Some(4));
}

// =============================================================================
// Scenario 7: Cross-check over prebuilt Phase 1–3 fixtures in `.tmp/fixtures`
// =============================================================================

#[test]
fn e2e_prebuilt_fixtures_cross_check() {
    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tmp/fixtures");
    if !fixtures_dir.is_dir() {
        // Gracefully skip when prebuilt `.tmp/fixtures` are absent (e.g. clean CI checkout).
        return;
    }

    // 05-core-rust-wasip1
    let f05 = fixtures_dir.join("05-core-rust-wasip1/module.wasm");
    if f05.exists() {
        let p = path_str(&f05);
        let report: AnalysisReport =
            serde_json::from_slice(&run_json_bytes(&[p])).expect("05 JSON round-trip");
        assert_eq!(report.input_kind, InputKind::CoreModule);
        assert_eq!(report.summary.core_module_count, 1);
        assert!(report.diagnostics.is_empty());
        let cm = report.core_module.as_ref().unwrap();
        assert!(cm.abi_profiles.contains(&AbiProfile::WasiPreview1));
        assert!(!cm.producers.is_empty());
        assert!(!cm.declared_target_features.is_empty());
        cli_cmd()
            .args([p, "--diagnostics", "--color", "never"])
            .assert()
            .success()
            .stdout(predicate::str::contains("Diagnostics: none"));
    }

    // 06-core-rust-wasip1-threads
    let f06 = fixtures_dir.join("06-core-rust-wasip1-threads/module.wasm");
    if f06.exists() {
        let p = path_str(&f06);
        let report: AnalysisReport =
            serde_json::from_slice(&run_json_bytes(&[p])).expect("06 JSON round-trip");
        assert_eq!(report.input_kind, InputKind::CoreModule);
        assert!(report.summary.has_shared_memory);
        assert!(report.diagnostics.is_empty());
        let cm = report.core_module.as_ref().unwrap();
        assert!(cm.abi_profiles.contains(&AbiProfile::WasiPreview1));
        assert!(cm.observed_features.iter().any(|f| f == "atomics"));
        assert!(cm.observed_features.iter().any(|f| f == "bulk-memory"));
    }

    // 10-component-rust-wasip2
    let f10 = fixtures_dir.join("10-component-rust-wasip2/component.wasm");
    if f10.exists() {
        let p = path_str(&f10);
        let report: AnalysisReport =
            serde_json::from_slice(&run_json_bytes(&[p])).expect("10 JSON round-trip");
        assert_eq!(report.input_kind, InputKind::Component);
        assert!(report.summary.core_module_count >= 3);
        assert!(report.summary.nested_component_count >= 1);
        let filtered = run_json(&[p, "--interface", "wasi:cli/stdout"]);
        assert!(
            filtered["summary"]["core_module_count"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );
    }

    // 11-component-rust-wasip3
    let f11 = fixtures_dir.join("11-component-rust-wasip3/component.wasm");
    if f11.exists() {
        let p = path_str(&f11);
        let report: AnalysisReport =
            serde_json::from_slice(&run_json_bytes(&[p])).expect("11 JSON round-trip");
        assert_eq!(report.input_kind, InputKind::Component);
        assert!(report.summary.core_module_count >= 3);
        let text = run_text(&[p, "--color", "never"]);
        assert!(text.contains("wasi:cli/stdout@0.3"));
        assert!(text.contains("stream.write"));
        assert!(text.contains("future.read"));
    }

    // 12-component-wac-composed
    let f12 = fixtures_dir.join("12-component-wac-composed/component.wasm");
    if f12.exists() {
        let p = path_str(&f12);
        let report: AnalysisReport =
            serde_json::from_slice(&run_json_bytes(&[p])).expect("12 JSON round-trip");
        assert_eq!(report.input_kind, InputKind::Component);
        assert_eq!(report.summary.core_module_count, 2);
        assert!(report.summary.nested_component_count >= 2);
        assert!(report.diagnostics.is_empty());
        let text = run_text(&[p, "--wiring", "--color", "never"]);
        assert!(text.contains("[host]"));
        assert!(text.contains("[internal]"));
    }

    // 13-diag-cabi-contract
    let f13 = fixtures_dir.join("13-diag-cabi-contract/component.wasm");
    if f13.exists() {
        let p = path_str(&f13);
        let diag = run_json(&[p, "--diagnostics"]);
        let codes: BTreeSet<&str> = diag["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        for expected in ["ABI001", "ABI002", "ABI003"] {
            assert!(codes.contains(expected), "13 missing {expected}: {codes:?}");
        }
    }

    // 14-diag-wasi-version-skew
    let f14 = fixtures_dir.join("14-diag-wasi-version-skew/component.wasm");
    if f14.exists() {
        let p = path_str(&f14);
        let diag = run_json(&[p, "--diagnostics"]);
        assert!(
            diag["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "WASI001")
        );
    }

    // 15-diag-lowlevel-mismatch
    let f15 = fixtures_dir.join("15-diag-lowlevel-mismatch/component.wasm");
    if f15.exists() {
        let p = path_str(&f15);
        let diag = run_json(&[p, "--diagnostics"]);
        let codes: BTreeSet<&str> = diag["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        for expected in ["MEM002", "FEAT001"] {
            assert!(codes.contains(expected), "15 missing {expected}: {codes:?}");
        }
    }

    // 16-diag-p1-adapter-anomalies
    let f16 = fixtures_dir.join("16-diag-p1-adapter-anomalies/component.wasm");
    if f16.exists() {
        let p = path_str(&f16);
        let diag = run_json(&[p, "--diagnostics"]);
        let codes: BTreeSet<&str> = diag["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        for expected in ["ADAPT001", "ADAPT002"] {
            assert!(codes.contains(expected), "16 missing {expected}: {codes:?}");
        }
    }
}
