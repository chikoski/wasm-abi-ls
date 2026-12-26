use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use wasm_abi_core::{AnalysisReport, InputKind, analyze_bytes, analyze_file};

const PHASE_1_AND_2_CASES: &[&str] = &[
    "01-core-all-entities",
    "02-core-abi-profiles",
    "03-core-reactor-lowlevel",
    "05-core-rust-wasip1",
    "06-core-rust-wasip1-threads",
    "07-component-single-canonical",
    "08-component-nested-multi-inst",
    "09-component-p1-adapter",
    "10-component-rust-wasip2",
    "11-component-rust-wasip3",
    "12-component-wac-composed",
    "17-invalid-bad-magic",
    "18-invalid-truncated-component",
];

#[derive(Debug, Deserialize)]
struct FixtureFile {
    id: String,
    build: FixtureBuild,
    valid_wasm: bool,
    expect: FixtureExpect,
}

#[derive(Debug, Deserialize)]
struct FixtureBuild {
    output: String,
}

#[derive(Debug, Deserialize)]
struct FixtureExpect {
    input_kind: String,
    parse_error: Option<String>,
    core_module_count: Option<usize>,
    core_module_count_min: Option<usize>,
    nested_component_count_min: Option<usize>,
    abi_profiles_include: Option<Vec<String>>,
    abi_evidence_include: Option<Vec<String>>,
    entity_kinds_include: Option<Vec<String>>,
    has_rec_group: Option<bool>,
    has_name_section: Option<bool>,
    module_name: Option<String>,
    function_names_include: Option<Vec<String>>,
    imports_include: Option<Vec<String>>,
    exports_include: Option<Vec<String>>,
    wit_interfaces_include: Option<Vec<String>>,
    canonical_ops_include: Option<Vec<String>>,
    string_encodings_include: Option<Vec<String>>,
    module_roles_include: Option<Vec<String>>,
    has_multi_instantiation: Option<bool>,
    has_shared_memory: Option<bool>,
    has_memory64: Option<bool>,
    has_multi_memory: Option<bool>,
    execution_models_include: Option<Vec<String>>,
    producers_present: Option<bool>,
    producers_include: Option<Vec<String>>,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn load_fixture_spec(case_id: &str) -> (FixtureFile, PathBuf) {
    let root = repo_root();
    let expected_path = root
        .join("fixtures")
        .join("cases")
        .join(case_id)
        .join("expected.json");
    let raw = std::fs::read_to_string(&expected_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", expected_path.display()));
    let spec: FixtureFile = serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", expected_path.display()));
    let wasm_path = root
        .join(".tmp")
        .join("fixtures")
        .join(case_id)
        .join(&spec.build.output);
    (spec, wasm_path)
}

fn assert_structural_expectations(spec: &FixtureFile, report: &AnalysisReport) {
    let expect = &spec.expect;
    assert_eq!(
        report.input_kind.as_str(),
        expect.input_kind,
        "{}: input_kind mismatch",
        spec.id
    );

    if let Some(count) = expect.core_module_count {
        assert_eq!(
            report.summary.core_module_count, count,
            "{}: core_module_count mismatch",
            spec.id
        );
    }
    if let Some(min) = expect.core_module_count_min {
        assert!(
            report.summary.core_module_count >= min,
            "{}: expected core_module_count >= {min}, got {}",
            spec.id,
            report.summary.core_module_count
        );
    }
    if let Some(min) = expect.nested_component_count_min {
        assert!(
            report.summary.nested_component_count >= min,
            "{}: expected nested_component_count >= {min}, got {}",
            spec.id,
            report.summary.nested_component_count
        );
    }

    let modules = report.all_core_modules();

    if let Some(expected_rec) = expect.has_rec_group {
        let actual = modules.iter().any(|m| m.has_rec_group);
        assert_eq!(actual, expected_rec, "{}: has_rec_group mismatch", spec.id);
    }
    if let Some(expected_name) = expect.has_name_section {
        let actual = modules.iter().any(|m| m.has_name_section);
        assert_eq!(
            actual, expected_name,
            "{}: has_name_section mismatch",
            spec.id
        );
    }
    if let Some(expected_mod_name) = &expect.module_name {
        assert!(
            modules
                .iter()
                .any(|m| m.name.as_deref() == Some(expected_mod_name.as_str())),
            "{}: missing module_name '{expected_mod_name}'",
            spec.id
        );
    }
    if let Some(expected_kinds) = &expect.entity_kinds_include {
        let actual_kinds: BTreeSet<&str> = modules
            .iter()
            .flat_map(|m| {
                m.imports
                    .iter()
                    .map(|i| i.kind.as_str())
                    .chain(m.exports.iter().map(|e| e.kind.as_str()))
            })
            .collect();
        for kind in expected_kinds {
            assert!(
                actual_kinds.contains(kind.as_str()),
                "{}: missing entity kind '{kind}', found {actual_kinds:?}",
                spec.id
            );
        }
    }
    if let Some(expected_fn_names) = &expect.function_names_include {
        let actual_names: BTreeSet<&str> = modules
            .iter()
            .flat_map(|m| m.function_names.values().map(String::as_str))
            .collect();
        for name in expected_fn_names {
            assert!(
                actual_names.contains(name.as_str()),
                "{}: missing function name '{name}', found {actual_names:?}",
                spec.id
            );
        }
    }
    if let Some(expected_imports) = &expect.imports_include {
        let actual_imports: BTreeSet<String> = modules
            .iter()
            .flat_map(|m| m.imports.iter().map(|i| i.qualified_name()))
            .chain(
                report
                    .all_components()
                    .into_iter()
                    .flat_map(|c| c.imports.iter().map(|i| i.name.clone())),
            )
            .collect();
        for imp in expected_imports {
            assert!(
                actual_imports.contains(imp),
                "{}: missing import '{imp}', found {actual_imports:?}",
                spec.id
            );
        }
    }
    if report.input_kind == InputKind::CoreModule
        && let Some(expected_exports) = &expect.exports_include
    {
        let actual_exports: BTreeSet<&str> = modules
            .iter()
            .flat_map(|m| m.exports.iter().map(|e| e.name.as_str()))
            .collect();
        for exp in expected_exports {
            assert!(
                actual_exports.contains(exp.as_str()),
                "{}: missing core export '{exp}', found {actual_exports:?}",
                spec.id
            );
        }
    }
    if let Some(shared) = expect.has_shared_memory {
        assert_eq!(
            report.summary.has_shared_memory, shared,
            "{}: has_shared_memory mismatch",
            spec.id
        );
    }
    if let Some(m64) = expect.has_memory64 {
        assert_eq!(
            report.summary.has_memory64, m64,
            "{}: has_memory64 mismatch",
            spec.id
        );
    }
    if let Some(multi) = expect.has_multi_memory {
        assert_eq!(
            report.summary.has_multi_memory, multi,
            "{}: has_multi_memory mismatch",
            spec.id
        );
    }

    let components = report.all_components();
    if let Some(present) = expect.producers_present {
        let has_prod = modules.iter().any(|m| !m.producers.is_empty())
            || components.iter().any(|c| !c.producers.is_empty());
        assert_eq!(has_prod, present, "{}: producers_present mismatch", spec.id);
    }
    if let Some(expected_prod) = &expect.producers_include {
        let entries: Vec<(String, String)> = modules
            .iter()
            .flat_map(|m| m.producers.iter())
            .chain(components.iter().flat_map(|c| c.producers.iter()))
            .flat_map(|f| f.entries.iter())
            .map(|e| (e.name.clone(), format!("{}={}", e.name, e.version)))
            .collect();
        for p in expected_prod {
            assert!(
                entries.iter().any(|(name, nv)| name == p || nv == p),
                "{}: missing producer '{p}', found {entries:?}",
                spec.id
            );
        }
    }

    // Verify JSON roundtrip serialization stability
    let json = serde_json::to_string(report).expect("serialize report");
    let decoded: AnalysisReport = serde_json::from_str(&json).expect("deserialize report");
    assert_eq!(&decoded, report, "{}: JSON roundtrip mismatch", spec.id);
}

fn assert_phase1_and_2_analysis_expectations(spec: &FixtureFile, report: &AnalysisReport) {
    let expect = &spec.expect;
    let modules = report.all_core_modules();
    let components = report.all_components();

    if let Some(expected_profiles) = &expect.abi_profiles_include {
        let actual: BTreeSet<&str> = modules
            .iter()
            .flat_map(|m| m.abi_profiles.iter().map(|p| p.as_str()))
            .collect();
        for p in expected_profiles {
            assert!(
                actual.contains(p.as_str()),
                "{}: missing abi_profile '{p}', found {actual:?}",
                spec.id
            );
        }
    }
    if let Some(expected_evidence) = &expect.abi_evidence_include {
        let actual: BTreeSet<&str> = modules
            .iter()
            .flat_map(|m| m.abi_evidence.iter().map(|e| e.symbol.as_str()))
            .collect();
        for ev in expected_evidence {
            assert!(
                actual.contains(ev.as_str()),
                "{}: missing abi_evidence '{ev}', found {actual:?}",
                spec.id
            );
        }
    }
    if let Some(expected_models) = &expect.execution_models_include {
        let actual: BTreeSet<&str> = modules
            .iter()
            .flat_map(|m| m.execution_models.iter().map(|e| e.as_str()))
            .collect();
        for em in expected_models {
            assert!(
                actual.contains(em.as_str()),
                "{}: missing execution_model '{em}', found {actual:?}",
                spec.id
            );
        }
    }
    if let Some(expected_multi_inst) = expect.has_multi_instantiation {
        assert_eq!(
            report.summary.has_multi_instantiation, expected_multi_inst,
            "{}: has_multi_instantiation mismatch",
            spec.id
        );
    }
    if let Some(expected_exports) = &expect.exports_include {
        let actual: BTreeSet<&str> = modules
            .iter()
            .flat_map(|m| m.exports.iter().map(|e| e.name.as_str()))
            .chain(
                components
                    .iter()
                    .flat_map(|c| c.exports.iter().map(|e| e.name.as_str())),
            )
            .collect();
        for exp in expected_exports {
            assert!(
                actual.contains(exp.as_str()),
                "{}: missing export '{exp}', found {actual:?}",
                spec.id
            );
        }
    }
    if let Some(expected_ops) = &expect.canonical_ops_include {
        let actual: BTreeSet<&str> = components
            .iter()
            .flat_map(|c| c.canonical_ops.iter().map(|op| op.op.as_str()))
            .collect();
        for op in expected_ops {
            assert!(
                actual.contains(op.as_str()),
                "{}: missing canonical op '{op}', found {actual:?}",
                spec.id
            );
        }
    }
    if let Some(expected_enc) = &expect.string_encodings_include {
        let actual: BTreeSet<&str> = components
            .iter()
            .flat_map(|c| {
                c.canonical_ops
                    .iter()
                    .filter_map(|op| op.options.string_encoding.map(|e| e.as_str()))
            })
            .collect();
        for enc in expected_enc {
            assert!(
                actual.contains(enc.as_str()),
                "{}: missing string encoding '{enc}', found {actual:?}",
                spec.id
            );
        }
    }
    if let Some(expected_wits) = &expect.wit_interfaces_include {
        let actual_ids: Vec<_> = components
            .iter()
            .flat_map(|c| c.wit_interfaces.iter().map(|w| &w.id))
            .collect();
        for query in expected_wits {
            assert!(
                actual_ids.iter().any(|id| id.matches_query(query)),
                "{}: missing wit interface matching '{query}', found {:?}",
                spec.id,
                actual_ids.iter().map(|id| &id.raw).collect::<Vec<_>>()
            );
        }
    }
    if let Some(expected_roles) = &expect.module_roles_include {
        let actual: BTreeSet<&str> = modules
            .iter()
            .filter_map(|m| m.role.as_ref().map(|r| r.role.as_str()))
            .collect();
        for role in expected_roles {
            assert!(
                actual.contains(role.as_str()),
                "{}: missing module role '{role}', found {actual:?}",
                spec.id
            );
        }
    }
}

#[test]
fn phase1_parser_and_core_sections_match_built_fixtures() {
    let mut tested = 0usize;
    for case_id in PHASE_1_AND_2_CASES {
        let (spec, wasm_path) = load_fixture_spec(case_id);
        if !wasm_path.exists() {
            eprintln!(
                "skipping {}: fixture binary not built at {}",
                case_id,
                wasm_path.display()
            );
            continue;
        }
        tested += 1;

        if spec.valid_wasm {
            let report = analyze_file(&wasm_path)
                .unwrap_or_else(|e| panic!("{case_id}: expected valid parse, got error: {e}"));
            assert_structural_expectations(&spec, &report);
            assert_phase1_and_2_analysis_expectations(&spec, &report);
        } else {
            let err = analyze_file(&wasm_path)
                .expect_err(&format!("{case_id}: expected parse error for invalid wasm"));
            if let Some(expected_err) = &spec.expect.parse_error {
                let actual = err
                    .parse_error_kind()
                    .map(|k| k.as_str().to_string())
                    .unwrap_or_else(|| "io".to_string());
                assert_eq!(
                    actual, *expected_err,
                    "{case_id}: parse_error mismatch (full err: {err})"
                );
            }
        }
    }
    eprintln!("verified structural expectations on {tested} built fixtures");
}

#[test]
fn inline_wat_core_and_component_smoke() {
    let root = repo_root();

    // Case 01: Core module with all 5 entity kinds, rec group, name section
    let core_wat = root.join("fixtures/cases/01-core-all-entities/module.wat");
    let wasm = wat::parse_file(&core_wat).expect("parse 01 wat");
    let report = analyze_bytes(&wasm).expect("analyze 01");
    let (spec, _) = load_fixture_spec("01-core-all-entities");
    assert_structural_expectations(&spec, &report);
    assert_phase1_and_2_analysis_expectations(&spec, &report);

    // Case 02: Coexisting ABI profiles
    let p2_wat = root.join("fixtures/cases/02-core-abi-profiles/module.wat");
    let wasm02 = wat::parse_file(&p2_wat).expect("parse 02 wat");
    let report02 = analyze_bytes(&wasm02).expect("analyze 02");
    let (spec02, _) = load_fixture_spec("02-core-abi-profiles");
    assert_structural_expectations(&spec02, &report02);
    assert_phase1_and_2_analysis_expectations(&spec02, &report02);

    // Case 07: Component with canonical lift/lower, resources, unversioned WIT
    let c07_wat = root.join("fixtures/cases/07-component-single-canonical/component.wat");
    let wasm07 = wat::parse_file(&c07_wat).expect("parse 07 wat");
    let report07 = analyze_bytes(&wasm07).expect("analyze 07");
    let (spec07, _) = load_fixture_spec("07-component-single-canonical");
    assert_structural_expectations(&spec07, &report07);
    assert_phase1_and_2_analysis_expectations(&spec07, &report07);

    // Case 08: Nested component & multi-instantiation
    let c08_wat = root.join("fixtures/cases/08-component-nested-multi-inst/component.wat");
    let wasm08 = wat::parse_file(&c08_wat).expect("parse 08 wat");
    let report08 = analyze_bytes(&wasm08).expect("analyze 08");
    let (spec08, _) = load_fixture_spec("08-component-nested-multi-inst");
    assert_structural_expectations(&spec08, &report08);
    assert_phase1_and_2_analysis_expectations(&spec08, &report08);

    // Case 17: Invalid magic
    let bad_magic = root.join("fixtures/cases/17-invalid-bad-magic/input.txt");
    let err = analyze_file(&bad_magic).expect_err("17 must fail");
    assert_eq!(
        err.parse_error_kind().map(|k| k.as_str()),
        Some("invalid_magic")
    );

    // Case 18: Truncated component (truncate case 07 at 40 bytes)
    let trunc_err = analyze_bytes(&wasm07[..40]).expect_err("truncated must fail");
    assert_eq!(
        trunc_err.parse_error_kind().map(|k| k.as_str()),
        Some("unexpected_eof")
    );
}
