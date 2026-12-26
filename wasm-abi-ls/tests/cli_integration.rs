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
