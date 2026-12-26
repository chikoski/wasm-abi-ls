use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("wasm-abi-ls should live directly under workspace root")
        .to_path_buf()
}

/// Holds either a prebuilt `.tmp/fixtures/...` path or a fallback compiled file in `.tmp/`.
struct FixtureFile {
    path: PathBuf,
    _temp_dir: Option<tempfile::TempDir>,
}

impl FixtureFile {
    fn as_str(&self) -> &str {
        self.path
            .to_str()
            .expect("fixture path must be valid UTF-8")
    }
}

fn temp_dir_in_repo() -> tempfile::TempDir {
    let tmp_base = repo_root().join(".tmp");
    std::fs::create_dir_all(&tmp_base).expect(".tmp directory should be writable");
    tempfile::tempdir_in(&tmp_base).expect("tempdir in .tmp should succeed")
}

/// Loads a prebuilt WAT fixture from `.tmp/fixtures`, falling back to compiling the checked-in
/// `.wat` source with `wat::parse_file` so CI passes without prebuilt `.tmp/fixtures`.
fn wat_fixture(case: &str, built_file: &str, wat_source: &str) -> FixtureFile {
    let prebuilt = repo_root()
        .join(".tmp")
        .join("fixtures")
        .join(case)
        .join(built_file);
    if prebuilt.exists() {
        return FixtureFile {
            path: prebuilt,
            _temp_dir: None,
        };
    }

    let src = repo_root()
        .join("fixtures")
        .join("cases")
        .join(case)
        .join(wat_source);
    let bytes = wat::parse_file(&src)
        .unwrap_or_else(|e| panic!("failed to compile WAT fixture {}: {e}", src.display()));
    let dir = temp_dir_in_repo();
    let out = dir.path().join(built_file);
    std::fs::write(&out, bytes).expect("write fallback fixture");
    FixtureFile {
        path: out,
        _temp_dir: Some(dir),
    }
}

fn raw_bad_magic_fixture() -> FixtureFile {
    let prebuilt = repo_root()
        .join(".tmp")
        .join("fixtures")
        .join("17-invalid-bad-magic")
        .join("invalid.wasm");
    if prebuilt.exists() {
        return FixtureFile {
            path: prebuilt,
            _temp_dir: None,
        };
    }
    let src = repo_root()
        .join("fixtures")
        .join("cases")
        .join("17-invalid-bad-magic")
        .join("input.txt");
    FixtureFile {
        path: src,
        _temp_dir: None,
    }
}

fn truncated_component_fixture() -> FixtureFile {
    let prebuilt = repo_root()
        .join(".tmp")
        .join("fixtures")
        .join("18-invalid-truncated-component")
        .join("truncated.wasm");
    if prebuilt.exists() {
        return FixtureFile {
            path: prebuilt,
            _temp_dir: None,
        };
    }
    let src = repo_root()
        .join("fixtures")
        .join("cases")
        .join("18-invalid-truncated-component")
        .join("component.wat");
    let mut bytes = wat::parse_file(&src).expect("compile truncated component source");
    bytes.truncate(40);
    let dir = temp_dir_in_repo();
    let out = dir.path().join("truncated.wasm");
    std::fs::write(&out, bytes).expect("write truncated component");
    FixtureFile {
        path: out,
        _temp_dir: Some(dir),
    }
}

fn optional_prebuilt_fixture(case: &str, file: &str) -> Option<PathBuf> {
    let path = repo_root()
        .join(".tmp")
        .join("fixtures")
        .join(case)
        .join(file);
    path.exists().then_some(path)
}

fn cli_cmd() -> Command {
    Command::cargo_bin("wasm-abi-ls").expect("wasm-abi-ls binary should build")
}

fn run_json(args: &[&str]) -> Value {
    let output = cli_cmd()
        .args(args)
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&output).expect("CLI --format json output must be valid JSON")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("fixture path must be valid UTF-8")
}

#[test]
fn core_module_summary_verbose_and_json() {
    let wasm = wat_fixture("01-core-all-entities", "module.wasm", "module.wat");
    let p = wasm.as_str();

    // Summary text
    cli_cmd()
        .args([p, "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Core Module"))
        .stdout(predicate::str::contains("module[0]"))
        .stdout(predicate::str::contains("\"all_entities\""))
        .stdout(predicate::str::contains("custom-core"))
        .stdout(predicate::str::contains("imports"))
        .stdout(predicate::str::contains("exports"))
        .stdout(predicate::str::contains("\x1b[").not());

    // Verbose text expands all 5 entity kinds & typed signatures
    cli_cmd()
        .args([p, "--verbose", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Imports"))
        .stdout(predicate::str::contains("Exports"))
        .stdout(predicate::str::contains("func ext::add_pair"))
        .stdout(predicate::str::contains("table ext::tbl"))
        .stdout(predicate::str::contains("memory ext::mem"))
        .stdout(predicate::str::contains("global ext::g_imm"))
        .stdout(predicate::str::contains("tag ext::err_tag"))
        .stdout(predicate::str::contains("compute_pair"));

    // JSON output matches Phase 1 contract
    let json = run_json(&[p]);
    assert_eq!(json["schema_version"], "1.0");
    assert_eq!(json["input_kind"], "core-module");
    assert_eq!(json["summary"]["core_module_count"], 1);
    assert_eq!(json["core_module"]["name"], "all_entities");
    assert_eq!(json["core_module"]["has_rec_group"], true);
    assert_eq!(json["core_module"]["has_name_section"], true);
    assert!(json.get("filter").is_none());
}

#[test]
fn core_abi_profiles_verbose_shows_evidence() {
    let wasm = wat_fixture("02-core-abi-profiles", "module.wasm", "module.wat");
    let p = wasm.as_str();

    cli_cmd()
        .args([p, "-v", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("wasi-preview1"))
        .stdout(predicate::str::contains("emscripten"))
        .stdout(predicate::str::contains("wasm-bindgen"))
        .stdout(predicate::str::contains("canonical-abi"))
        .stdout(predicate::str::contains("ABI evidence"))
        .stdout(predicate::str::contains("cabi_realloc"));
}

#[test]
fn component_single_canonical_text_wiring_interface_and_json() {
    let wasm = wat_fixture(
        "07-component-single-canonical",
        "component.wasm",
        "component.wat",
    );
    let p = wasm.as_str();

    // Summary & verbose text
    cli_cmd()
        .args([p, "--verbose", "--wiring", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Component"))
        .stdout(predicate::str::contains("2 core modules"))
        .stdout(predicate::str::contains("acme:demo/greeter"))
        .stdout(predicate::str::contains("acme:demo/log"))
        .stdout(predicate::str::contains("encoding=utf8"))
        .stdout(predicate::str::contains("Wiring:"));

    // Filter by WIT interface name
    let filtered_json = run_json(&[p, "--interface", "acme:demo/greeter"]);
    assert_eq!(filtered_json["schema_version"], "1.0");
    assert_eq!(filtered_json["filter"]["interface"], "acme:demo/greeter");
    assert!(
        filtered_json["summary"]["core_module_count"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );

    // Full JSON checks Phase 1 + Phase 2 fields
    let json = run_json(&[p]);
    assert_eq!(json["schema_version"], "1.0");
    assert_eq!(json["input_kind"], "component");
    assert_eq!(json["summary"]["core_module_count"], 2);
    assert!(json["root_component"]["wiring"]["core_instances"].is_array());
    assert!(json["root_component"]["canonical_ops"].is_array());
    assert!(json["root_component"]["wit_interfaces"].is_array());
}

#[test]
fn component_nested_multi_inst_module_selectors_and_wiring() {
    let wasm = wat_fixture(
        "08-component-nested-multi-inst",
        "component.wasm",
        "component.wat",
    );
    let p = wasm.as_str();

    cli_cmd()
        .args([p, "--wiring", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("multi-instantiation"))
        .stdout(predicate::str::contains("component[0]"))
        .stdout(predicate::str::contains("Wiring:"));

    // Filter by nested module path
    let nested_json = run_json(&[p, "--module", "component[0]/module[0]"]);
    assert_eq!(nested_json["summary"]["core_module_count"], 1);
    assert_eq!(
        nested_json["root_component"]["core_modules"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        nested_json["root_component"]["nested_components"][0]["core_modules"][0]["path"],
        "component[0]/module[0]"
    );

    // Filter by index `0`
    let idx_json = run_json(&[p, "--module", "0"]);
    assert!(
        idx_json["summary"]["core_module_count"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );
}

#[test]
fn module_filter_by_name_works() {
    let wasm = wat_fixture("01-core-all-entities", "module.wasm", "module.wat");
    let p = wasm.as_str();

    let json = run_json(&[p, "--module", "all_entities"]);
    assert_eq!(json["core_module"]["name"], "all_entities");
    assert_eq!(json["filter"]["matched_core_modules"], 1);
}

#[test]
fn component_p1_adapter_hide_shims_hide_adapters_and_interface_filter() {
    let wasm = wat_fixture("09-component-p1-adapter", "component.wasm", "component.wat");
    let p = wasm.as_str();

    // Unfiltered shows 4 core modules with roles and logical WIT relations
    cli_cmd()
        .args([p, "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("4 core modules"))
        .stdout(predicate::str::contains("[role: adapter"))
        .stdout(predicate::str::contains("[role: shim]"))
        .stdout(predicate::str::contains("[role: user]"))
        .stdout(predicate::str::contains("wasi:cli/stdout@0.2.0"));

    // --hide-shims hides shim modules
    let no_shims = run_json(&[p, "--hide-shims"]);
    assert!(no_shims["filter"]["hidden_shims"].as_u64().unwrap_or(0) >= 1);
    for m in no_shims["root_component"]["core_modules"]
        .as_array()
        .unwrap()
    {
        assert_ne!(m["role"]["role"], "shim");
    }

    // --hide-adapters hides adapter modules
    let no_adapters = run_json(&[p, "--hide-adapters"]);
    assert!(
        no_adapters["filter"]["hidden_adapters"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );
    for m in no_adapters["root_component"]["core_modules"]
        .as_array()
        .unwrap()
    {
        assert_ne!(m["role"]["role"], "adapter");
    }

    // Combined: --hide-shims --hide-adapters --interface wasi:cli/stdout still finds user app via logical WIT relation
    let combined = run_json(&[
        p,
        "--hide-shims",
        "--hide-adapters",
        "--interface",
        "wasi:cli/stdout",
    ]);
    let mods = combined["root_component"]["core_modules"]
        .as_array()
        .unwrap();
    assert!(
        !mods.is_empty(),
        "user module should match via logical WIT relation"
    );
    for m in mods {
        assert_eq!(m["role"]["role"], "user");
    }
}

#[test]
fn component_wac_composed_distinguishes_host_and_internal_wit() {
    let Some(wasm) = optional_prebuilt_fixture("12-component-wac-composed", "component.wasm")
    else {
        return;
    };
    let p = path_str(&wasm);

    cli_cmd()
        .args([p, "--wiring", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("acme:app/run@0.1.0"))
        .stdout(predicate::str::contains("[host]"))
        .stdout(predicate::str::contains("acme:math/ops@0.1.0"))
        .stdout(predicate::str::contains("[internal]"));

    let internal_json = run_json(&[p, "--interface", "acme:math/ops"]);
    assert_eq!(internal_json["summary"]["core_module_count"], 2);

    let host_json = run_json(&[p, "--interface", "acme:app/run"]);
    assert_eq!(host_json["summary"]["core_module_count"], 1);

    let json = run_json(&[p]);
    assert_eq!(json["input_kind"], "component");
    assert_eq!(json["summary"]["core_module_count"], 2);
    assert!(json["summary"]["nested_component_count"].as_u64().unwrap() >= 2);
}

#[test]
fn real_wasip2_and_wasip3_components_render_and_filter() {
    if let Some(wasip2) = optional_prebuilt_fixture("10-component-rust-wasip2", "component.wasm") {
        let p2_json = run_json(&[path_str(&wasip2), "--interface", "wasi:cli/stdout"]);
        assert_eq!(p2_json["input_kind"], "component");
        assert!(
            p2_json["summary"]["core_module_count"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );
    }

    if let Some(wasip3) = optional_prebuilt_fixture("11-component-rust-wasip3", "component.wasm") {
        let p3_json = run_json(&[path_str(&wasip3), "--interface", "wasi:cli/stdout@0.3"]);
        assert_eq!(p3_json["input_kind"], "component");
        assert!(
            p3_json["summary"]["core_module_count"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );

        cli_cmd()
            .args([path_str(&wasip3), "--color", "never"])
            .assert()
            .success()
            .stdout(predicate::str::contains("stream.write"))
            .stdout(predicate::str::contains("future.read"))
            .stdout(predicate::str::contains("async"));
    }
}

#[test]
fn color_suppression_with_flag_and_no_color_env() {
    let wasm = wat_fixture("01-core-all-entities", "module.wasm", "module.wat");
    let p = wasm.as_str();

    // --color never suppresses ANSI codes
    cli_cmd()
        .args([p, "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[").not());

    // NO_COLOR=1 suppresses ANSI codes in default auto mode
    cli_cmd()
        .env("NO_COLOR", "1")
        .args([p, "--color", "auto"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[").not());

    // --color always emits ANSI codes
    cli_cmd()
        .args([p, "--color", "always"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b["));
}

#[test]
fn distinct_non_zero_exit_codes_for_io_parse_and_no_match() {
    let nonexistent = repo_root()
        .join(".tmp")
        .join("definitely-missing-file.wasm");
    let bad_magic = raw_bad_magic_fixture();
    let truncated = truncated_component_fixture();
    let valid_core = wat_fixture("01-core-all-entities", "module.wasm", "module.wat");

    let io_out = cli_cmd()
        .arg(path_str(&nonexistent))
        .output()
        .expect("command should run");
    let io_code = io_out.status.code().expect("should have exit code");
    assert_ne!(io_code, 0, "I/O error must be non-zero");

    let bad_magic_out = cli_cmd()
        .arg(bad_magic.as_str())
        .output()
        .expect("command should run");
    let bad_magic_code = bad_magic_out.status.code().expect("should have exit code");
    assert_ne!(bad_magic_code, 0, "bad magic must be non-zero");
    assert!(
        String::from_utf8_lossy(&bad_magic_out.stderr).contains("invalid_magic"),
        "stderr should identify invalid_magic: {}",
        String::from_utf8_lossy(&bad_magic_out.stderr)
    );

    let truncated_out = cli_cmd()
        .arg(truncated.as_str())
        .output()
        .expect("command should run");
    let truncated_code = truncated_out.status.code().expect("should have exit code");
    assert_ne!(truncated_code, 0, "truncated component must be non-zero");
    assert!(
        String::from_utf8_lossy(&truncated_out.stderr).contains("unexpected_eof"),
        "stderr should identify unexpected_eof: {}",
        String::from_utf8_lossy(&truncated_out.stderr)
    );

    let no_match_mod_out = cli_cmd()
        .args([valid_core.as_str(), "--module", "nonexistent_mod"])
        .output()
        .expect("command should run");
    let no_match_code = no_match_mod_out
        .status
        .code()
        .expect("should have exit code");
    assert_ne!(no_match_code, 0, "unmatched filter must be non-zero");

    let no_match_iface_out = cli_cmd()
        .args([valid_core.as_str(), "--interface", "no:such/interface"])
        .output()
        .expect("command should run");
    assert_eq!(
        no_match_iface_out.status.code(),
        Some(no_match_code),
        "unmatched --interface should share no-match exit code"
    );

    // Distinctness across error classes
    assert_ne!(
        io_code, bad_magic_code,
        "I/O and parse exit codes must differ"
    );
    assert_ne!(
        io_code, no_match_code,
        "I/O and no-match exit codes must differ"
    );
    assert_ne!(
        bad_magic_code, no_match_code,
        "parse and no-match exit codes must differ"
    );
    assert_eq!(
        bad_magic_code, truncated_code,
        "parse errors should share the parse error exit code"
    );
}

#[test]
fn text_output_snapshot_stability_on_synthetic_core_module() {
    let temp_dir = temp_dir_in_repo();
    let wasm_path = temp_dir.path().join("snapshot.wasm");

    let wat_src = r#"
        (module $snap_demo
            (import "env" "log" (func $log (param i32)))
            (memory (export "memory") 1 4)
            (func (export "add") (param i32 i32) (result i32)
                local.get 0
                local.get 1
                i32.add)
        )
    "#;
    let bytes = wat::parse_str(wat_src).expect("WAT should compile");
    std::fs::write(&wasm_path, &bytes).expect("write temp wasm");

    let run1 = cli_cmd()
        .args([path_str(&wasm_path), "--verbose", "--color", "never"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let run2 = cli_cmd()
        .args([path_str(&wasm_path), "--verbose", "--color", "never"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    assert_eq!(
        run1, run2,
        "text output must be byte-for-byte deterministic"
    );

    let rendered = String::from_utf8(run1).expect("UTF-8 output");
    let expected_lines = [
        format!("Core Module ({} bytes)", bytes.len()),
        format!("└── module[0] \"snap_demo\" ({} bytes)", bytes.len()),
        "    ABI: custom-core".to_string(),
        "    Imports (1):".to_string(),
        "      - func env::log : (i32)".to_string(),
        "    Exports (2):".to_string(),
        "      - memory memory : memory 1 4".to_string(),
        "      - func add : (i32, i32) -> i32".to_string(),
    ];
    for expected in &expected_lines {
        assert!(
            rendered.contains(expected),
            "expected snapshot line `{expected}` in:\n{rendered}"
        );
    }
}

#[test]
fn phase3_lowlevel_abi_and_section_summary_text_and_json() {
    let wasm = wat_fixture("03-core-reactor-lowlevel", "module.wasm", "module.wat");
    let p = wasm.as_str();

    // Default text includes low-level memory, stack/allocator symbols, lifecycle, and observed features
    let assert = cli_cmd()
        .args([p, "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Target features:"))
        .stdout(predicate::str::contains("Observed features:"))
        .stdout(predicate::str::contains("simd128"))
        .stdout(predicate::str::contains("Memory (2):"))
        .stdout(predicate::str::contains(
            "mem[0] memory32 1..4 (defined, export: memory)",
        ))
        .stdout(predicate::str::contains(
            "mem[1] memory64 1..2 (defined, export: memory64)",
        ))
        .stdout(predicate::str::contains("Low-level symbols:"))
        .stdout(predicate::str::contains("__stack_pointer"))
        .stdout(predicate::str::contains("cabi_realloc"))
        .stdout(predicate::str::contains("Lifecycle:"))
        .stdout(predicate::str::contains("_initialize"))
        .stdout(predicate::str::contains("indirect-table (4.. funcref)"))
        .stdout(predicate::str::contains("Section summary").not());

    // Prebuilt `03` fixture has patched producers & target_features; raw WAT fallback has none.
    if wasm._temp_dir.is_none() {
        assert
            .stdout(predicate::str::contains("+simd128"))
            .stdout(predicate::str::contains("Producers:"));
    } else {
        assert.stdout(predicate::str::contains("Target features: none"));
    }

    // --section-summary shows section names, sizes, and totals without --verbose
    cli_cmd()
        .args([p, "--section-summary", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Section summary ("))
        .stdout(predicate::str::contains("bytes total):"))
        .stdout(predicate::str::contains("- memory:"))
        .stdout(predicate::str::contains("- export:"))
        .stdout(predicate::str::contains("Exports (").not());

    // --verbose expands low-level symbol signatures and also includes section summary
    cli_cmd()
        .args([p, "--verbose", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "[stack] export global __stack_pointer : global (mut i32)",
        ))
        .stdout(predicate::str::contains(
            "[allocator] export func cabi_realloc : (i32, i32, i32, i32) -> i32",
        ))
        .stdout(predicate::str::contains("Section summary ("));

    // Component --section-summary shows component and core module section summaries
    let comp = wat_fixture(
        "07-component-single-canonical",
        "component.wasm",
        "component.wat",
    );
    cli_cmd()
        .args([comp.as_str(), "--section-summary", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Section summary ("))
        .stdout(predicate::str::contains("- core-module:"))
        .stdout(predicate::str::contains("- canon:"));

    // JSON output exposes low_level_abi, observed_features, and preserves Phase 1/2 fields
    let json = run_json(&[p]);
    assert_eq!(json["schema_version"], "1.0");
    assert_eq!(json["input_kind"], "core-module");
    assert_eq!(json["core_module"]["low_level_abi"]["memory"]["count"], 2);
    assert_eq!(
        json["core_module"]["low_level_abi"]["memory"]["has_memory64"],
        true
    );
    assert_eq!(
        json["core_module"]["low_level_abi"]["lifecycle"]["has_reactor_init"],
        true
    );
    assert_eq!(
        json["core_module"]["low_level_abi"]["lifecycle"]["has_indirect_function_table"],
        true
    );
    assert!(
        json["core_module"]["low_level_abi"]["stack_allocator"]["symbols"]
            .as_array()
            .unwrap()
            .len()
            >= 5
    );
    assert!(
        json["core_module"]["observed_features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "simd128")
    );
    assert_eq!(json["summary"]["diagnostic_count"], 0);
}

#[test]
fn phase3_stripped_module_and_producers_declared_vs_observed_features() {
    use std::borrow::Cow;

    // 1. Stripped fixture: no declared target_features or producers, observed features present
    let stripped = wat_fixture("04-core-stripped-features", "module.wasm", "module.wat");
    cli_cmd()
        .args([stripped.as_str(), "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Target features: none"))
        .stdout(predicate::str::contains(
            "Observed features: bulk-memory, simd128",
        ))
        .stdout(predicate::str::contains("Producers:").not());

    let stripped_json = run_json(&[stripped.as_str()]);
    assert!(
        stripped_json["core_module"]
            .get("declared_target_features")
            .is_none()
    );
    assert_eq!(
        stripped_json["core_module"]["observed_features"],
        serde_json::json!(["bulk-memory", "simd128"])
    );

    // 2. Synthetic binary with producers + conflicting target_features (-simd128 while executing v128.const)
    let base_bytes = wat::parse_str(
        r#"
        (module
          (func (export "simd_fn") (result i32)
            v128.const i32x4 1 2 3 4
            i32x4.extract_lane 0)
        )
        "#,
    )
    .expect("valid simd wat");

    let mut prod_sec = wasm_encoder::ProducersSection::new();
    let mut lang = wasm_encoder::ProducersField::new();
    lang.value("Rust", "1.88.0");
    prod_sec.field("language", &lang);
    let mut tool = wasm_encoder::ProducersField::new();
    tool.value("rustc", "1.88.0");
    prod_sec.field("processed-by", &tool);

    // Encode target_features payload: count=3, +bulk-memory, -simd128, =mutable-globals
    let mut tf_payload = Vec::new();
    tf_payload.push(3u8);
    for (prefix, name) in [
        (b'+', "bulk-memory"),
        (b'-', "simd128"),
        (b'=', "mutable-globals"),
    ] {
        tf_payload.push(prefix);
        tf_payload.push(name.len() as u8);
        tf_payload.extend_from_slice(name.as_bytes());
    }

    let mut extra = wasm_encoder::Module::new();
    extra.section(&prod_sec);
    extra.section(&wasm_encoder::CustomSection {
        name: Cow::Borrowed("target_features"),
        data: Cow::Borrowed(&tf_payload),
    });
    let extra_bytes = extra.finish();
    // Append custom section bytes (skip 8-byte wasm header from `extra_bytes`)
    let mut combined = base_bytes;
    combined.extend_from_slice(&extra_bytes[8..]);

    let temp_dir = temp_dir_in_repo();
    let wasm_path = temp_dir.path().join("feat_conflict.wasm");
    std::fs::write(&wasm_path, &combined).expect("write feat_conflict.wasm");
    let p = path_str(&wasm_path);

    // Default text shows Producers, Target features, Observed features separately, AND FEAT001 diagnostic
    cli_cmd()
        .args([p, "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[1 error]"))
        .stdout(predicate::str::contains("Producers:"))
        .stdout(predicate::str::contains("language: Rust=1.88.0"))
        .stdout(predicate::str::contains("processed-by: rustc=1.88.0"))
        .stdout(predicate::str::contains(
            "Target features: +bulk-memory, -simd128, =mutable-globals",
        ))
        .stdout(predicate::str::contains("Observed features: simd128"))
        .stdout(predicate::str::contains("Diagnostics (1: 1 error):"))
        .stdout(predicate::str::contains("[error] FEAT001 (module[0]):"));

    let json = run_json(&[p]);
    assert_eq!(json["summary"]["diagnostic_count"], 1);
    assert_eq!(json["summary"]["error_count"], 1);
    assert_eq!(json["diagnostics"][0]["code"], "FEAT001");
    assert_eq!(json["diagnostics"][0]["severity"], "error");
    assert_eq!(
        json["core_module"]["producers"][0]["entries"][0]["name"],
        "Rust"
    );
    assert_eq!(
        json["core_module"]["declared_target_features"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        json["core_module"]["observed_features"],
        serde_json::json!(["simd128"])
    );
}

#[test]
fn phase3_diagnostics_mode_only_warnings_and_clean_input() {
    // 1. Diagnostic-rich component: 13-diag-cabi-contract (ABI001 error, ABI002 warning, ABI003 warning)
    let diag_cabi = wat_fixture("13-diag-cabi-contract", "component.wasm", "component.wat");
    let p = diag_cabi.as_str();

    // Default tree mode includes header badge, tree, and Diagnostics section
    cli_cmd()
        .args([p, "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[1 error, 2 warnings]"))
        .stdout(predicate::str::contains("module[0]"))
        .stdout(predicate::str::contains(
            "Diagnostics (3: 1 error, 2 warnings):",
        ))
        .stdout(predicate::str::contains("[error] ABI001 (module[0]):"))
        .stdout(predicate::str::contains("[warning] ABI002 (root):"))
        .stdout(predicate::str::contains("[warning] ABI003 (module[0]):"))
        .stdout(predicate::str::contains("evidence:"));

    // --diagnostics focuses on header + diagnostics without full module tree
    cli_cmd()
        .args([p, "--diagnostics", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Component ("))
        .stdout(predicate::str::contains(
            "Diagnostics (3: 1 error, 2 warnings):",
        ))
        .stdout(predicate::str::contains("[error] ABI001"))
        .stdout(predicate::str::contains("[warning] ABI002"))
        .stdout(predicate::str::contains("[warning] ABI003"))
        .stdout(predicate::str::contains("ABI:").not());

    // --diagnostics --format json returns focused JSON envelope
    let diag_json = run_json(&[p, "--diagnostics"]);
    assert_eq!(diag_json["schema_version"], "1.0");
    assert_eq!(diag_json["input_kind"], "component");
    assert!(diag_json.get("root_component").is_none());
    assert_eq!(diag_json["summary"]["diagnostic_count"], 3);
    assert_eq!(diag_json["summary"]["error_count"], 1);
    assert_eq!(diag_json["summary"]["warning_count"], 2);
    assert_eq!(diag_json["diagnostics"].as_array().unwrap().len(), 3);

    // --only-warnings reflects in FilterSummary and text Filter note
    cli_cmd()
        .args([p, "--diagnostics", "--only-warnings", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Filter: only-warnings"))
        .stdout(predicate::str::contains("ABI001"))
        .stdout(predicate::str::contains("ABI002"))
        .stdout(predicate::str::contains("ABI003"));

    let warn_json = run_json(&[p, "--only-warnings"]);
    assert_eq!(warn_json["filter"]["only_warnings"], true);
    assert_eq!(warn_json["filter"]["total_diagnostics"], 3);
    assert_eq!(warn_json["filter"]["matched_diagnostics"], 3);
    assert_eq!(warn_json["filter"]["hidden_info_diagnostics"], 0);
    assert_eq!(warn_json["summary"]["diagnostic_count"], 3);

    // 2. Other diagnostic fixtures (WASI001, MEM002, ADAPT001)
    let skew = wat_fixture(
        "14-diag-wasi-version-skew",
        "component.wasm",
        "component.wat",
    );
    cli_cmd()
        .args([skew.as_str(), "--diagnostics", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[warning] WASI001"));

    let mem_mismatch = wat_fixture(
        "15-diag-lowlevel-mismatch",
        "component.wasm",
        "component.wat",
    );
    cli_cmd()
        .args([mem_mismatch.as_str(), "--diagnostics", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[warning] MEM002"));

    let p1_anom = wat_fixture(
        "16-diag-p1-adapter-anomalies",
        "component.wasm",
        "component.wat",
    );
    cli_cmd()
        .args([p1_anom.as_str(), "--diagnostics", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[warning] ADAPT001"));

    // 3. Clean input with no diagnostics
    let clean = wat_fixture(
        "07-component-single-canonical",
        "component.wasm",
        "component.wat",
    );
    cli_cmd()
        .args([clean.as_str(), "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Diagnostics").not());

    cli_cmd()
        .args([clean.as_str(), "--diagnostics", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Diagnostics: none"));

    let clean_diag_json = run_json(&[clean.as_str(), "--diagnostics"]);
    assert_eq!(clean_diag_json["summary"]["diagnostic_count"], 0);
    assert_eq!(clean_diag_json["diagnostics"].as_array().unwrap().len(), 0);
}

#[test]
fn phase3_abi_filter_matches_prunes_and_preserves_exit_codes() {
    // 1. Multi-profile Core module fixture
    let profiles = wat_fixture("02-core-abi-profiles", "module.wasm", "module.wat");
    for profile in [
        "wasi-preview1",
        "emscripten",
        "wasm-bindgen",
        "canonical-abi",
    ] {
        let json = run_json(&[profiles.as_str(), "--abi", profile]);
        assert_eq!(json["filter"]["abi"], profile);
        assert_eq!(json["filter"]["matched_core_modules"], 1);
    }

    // No match returns exit code 4 (matching --module / --interface)
    let no_match = cli_cmd()
        .args([profiles.as_str(), "--abi", "custom-core"])
        .output()
        .expect("command should run");
    assert_eq!(no_match.status.code(), Some(4));
    assert!(
        String::from_utf8_lossy(&no_match.stderr).contains("--abi 'custom-core'"),
        "stderr should report unmatched --abi: {}",
        String::from_utf8_lossy(&no_match.stderr)
    );

    // Invalid --abi value returns clap usage error exit code 2
    let invalid_arg = cli_cmd()
        .args([profiles.as_str(), "--abi", "not-a-real-abi"])
        .output()
        .expect("command should run");
    assert_eq!(invalid_arg.status.code(), Some(2));

    // 2. Multi-module synthetic Component filtering by --abi
    let comp_wat = r#"
        (component
          (core module $p1_mod
            (import "wasi_snapshot_preview1" "proc_exit" (func (param i32)))
            (func (export "_start") nop)
          )
          (core module $plain_mod
            (func (export "add") (param i32 i32) (result i32)
              local.get 0
              local.get 1
              i32.add)
          )
        )
    "#;
    let comp_bytes = wat::parse_str(comp_wat).expect("valid component wat");
    let temp_dir = temp_dir_in_repo();
    let comp_path = temp_dir.path().join("abi_filter_comp.wasm");
    std::fs::write(&comp_path, &comp_bytes).expect("write abi_filter_comp.wasm");
    let p = path_str(&comp_path);

    let p1_json = run_json(&[p, "--abi", "wasi-preview1"]);
    assert_eq!(p1_json["filter"]["abi"], "wasi-preview1");
    assert_eq!(p1_json["filter"]["total_core_modules"], 2);
    assert_eq!(p1_json["filter"]["matched_core_modules"], 1);
    assert_eq!(
        p1_json["root_component"]["core_modules"][0]["path"],
        "module[0]"
    );

    cli_cmd()
        .args([p, "--abi", "custom-core", "--color", "never"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Filter: abi=custom-core"))
        .stdout(predicate::str::contains("module[1]"))
        .stdout(predicate::str::contains("module[0]").not());
}

#[test]
fn phase3_non_tty_and_no_color_suppress_ansi_escapes() {
    let core = wat_fixture("01-core-all-entities", "module.wasm", "module.wat");
    let diag = wat_fixture("13-diag-cabi-contract", "component.wasm", "component.wat");

    // 1. Default auto mode on piped (non-TTY) stdout without NO_COLOR must suppress all ANSI escapes
    cli_cmd()
        .env_remove("NO_COLOR")
        .arg(core.as_str())
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[").not());

    cli_cmd()
        .env_remove("NO_COLOR")
        .args([diag.as_str(), "--diagnostics"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[error] ABI001"))
        .stdout(predicate::str::contains("\x1b[").not());

    // 2. NO_COLOR=1 suppresses ANSI escapes in default auto mode
    cli_cmd()
        .env("NO_COLOR", "1")
        .args([diag.as_str(), "--diagnostics", "--color", "auto"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[").not());

    // 3. Empty NO_COLOR="" on non-TTY still suppresses ANSI escapes
    cli_cmd()
        .env("NO_COLOR", "")
        .args([diag.as_str(), "--diagnostics", "--color", "auto"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[").not());

    // 4. --color always emits ANSI escapes including red (31) for error and yellow (33) for warning
    cli_cmd()
        .env("NO_COLOR", "1")
        .args([diag.as_str(), "--diagnostics", "--color", "always"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[31m[error]\x1b[0m"))
        .stdout(predicate::str::contains("\x1b[33m[warning]\x1b[0m"));
}
