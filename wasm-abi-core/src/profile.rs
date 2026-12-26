use std::collections::{BTreeMap, BTreeSet};

use crate::model::{AbiEvidence, AbiProfile, CoreModuleInfo, EntityKind, ExecutionModel};

/// Classifies a Core Wasm module's ABI profiles, evidence symbols, and execution models (Issue #7).
///
/// Supports coexisting profiles on a single module, records all matching evidence symbols
/// deterministically, and falls back to `AbiProfile::CustomCore` only when no known ABI
/// markers are present.
pub fn classify_core_module(module: &mut CoreModuleInfo) {
    let mut profiles = BTreeSet::new();
    // Deduplicate evidence deterministically by `(profile, symbol)`.
    let mut evidence_map: BTreeMap<(AbiProfile, String), String> = BTreeMap::new();

    let mut has_wasi_p1_import = false;

    for import in &module.imports {
        let qualified = import.qualified_name();

        // 1. WASI Preview 1 imports
        if is_wasi_p1_module(&import.module) {
            has_wasi_p1_import = true;
            profiles.insert(AbiProfile::WasiPreview1);
            evidence_map
                .entry((AbiProfile::WasiPreview1, qualified.clone()))
                .or_insert_with(|| "imports WASI Preview 1 interface".to_string());
        }

        // 2. Emscripten imports
        if let Some(reason) = classify_emscripten_import(&import.module, &import.name) {
            profiles.insert(AbiProfile::Emscripten);
            evidence_map
                .entry((AbiProfile::Emscripten, qualified.clone()))
                .or_insert_with(|| reason.to_string());
        }

        // 3. wasm-bindgen imports
        if let Some(reason) = classify_wasm_bindgen_import(&import.module, &import.name) {
            profiles.insert(AbiProfile::WasmBindgen);
            evidence_map
                .entry((AbiProfile::WasmBindgen, qualified.clone()))
                .or_insert_with(|| reason.to_string());
        }

        // 4. Canonical ABI imports
        if let Some(reason) = classify_canonical_import(&import.module, &import.name) {
            profiles.insert(AbiProfile::CanonicalAbi);
            evidence_map
                .entry((AbiProfile::CanonicalAbi, qualified))
                .or_insert_with(|| reason.to_string());
        }
    }

    let mut has_start_export = false;
    let mut has_initialize_export = false;
    let mut has_wasi_thread_start = false;
    let mut has_non_realloc_func_export = false;

    for export in &module.exports {
        if export.kind == EntityKind::Func {
            if export.name == "_start" {
                has_start_export = true;
            } else if export.name == "_initialize" {
                has_initialize_export = true;
            }
            if !is_canonical_realloc_name(&export.name) {
                has_non_realloc_func_export = true;
            }
        }

        // 1. WASI Preview 1 exports
        if export.name == "wasi_thread_start" {
            has_wasi_thread_start = true;
            profiles.insert(AbiProfile::WasiPreview1);
            evidence_map
                .entry((AbiProfile::WasiPreview1, export.name.clone()))
                .or_insert_with(|| "exports WASI Preview 1 threads entry point".to_string());
        }

        // 2. Emscripten exports
        if let Some(reason) = classify_emscripten_export(&export.name) {
            profiles.insert(AbiProfile::Emscripten);
            evidence_map
                .entry((AbiProfile::Emscripten, export.name.clone()))
                .or_insert_with(|| reason.to_string());
        }

        // 3. wasm-bindgen exports
        if let Some(reason) = classify_wasm_bindgen_export(&export.name) {
            profiles.insert(AbiProfile::WasmBindgen);
            evidence_map
                .entry((AbiProfile::WasmBindgen, export.name.clone()))
                .or_insert_with(|| reason.to_string());
        }

        // 4. Canonical ABI exports
        if let Some(reason) = classify_canonical_export(&export.name) {
            profiles.insert(AbiProfile::CanonicalAbi);
            evidence_map
                .entry((AbiProfile::CanonicalAbi, export.name.clone()))
                .or_insert_with(|| reason.to_string());
        }
    }

    // Attach WASI Preview 1 entry-point export evidence only when the module actually uses
    // WASI Preview 1 imports or `wasi_thread_start`, avoiding false positives on non-P1
    // reactors or custom Core modules.
    if has_wasi_p1_import || has_wasi_thread_start {
        if has_start_export {
            evidence_map
                .entry((AbiProfile::WasiPreview1, "_start".to_string()))
                .or_insert_with(|| "exports WASI Preview 1 command entry point".to_string());
        }
        if has_initialize_export {
            evidence_map
                .entry((AbiProfile::WasiPreview1, "_initialize".to_string()))
                .or_insert_with(|| "exports WASI Preview 1 reactor initializer".to_string());
        }
    }

    if profiles.is_empty() {
        profiles.insert(AbiProfile::CustomCore);
    }

    module.abi_profiles = profiles.into_iter().collect();
    module.abi_evidence = evidence_map
        .into_iter()
        .map(|((profile, symbol), reason)| AbiEvidence {
            profile,
            symbol,
            reason,
        })
        .collect();

    let mut execution_models = Vec::new();
    if has_start_export {
        execution_models.push(ExecutionModel::Command);
    }
    if has_initialize_export {
        execution_models.push(ExecutionModel::Reactor);
    }
    if module.has_start_section {
        execution_models.push(ExecutionModel::StartSection);
    }
    if execution_models.is_empty() && has_non_realloc_func_export {
        execution_models.push(ExecutionModel::Library);
    }
    module.execution_models = execution_models;
}

fn is_wasi_p1_module(module_name: &str) -> bool {
    matches!(module_name, "wasi_snapshot_preview1" | "wasi_unstable")
}

fn classify_emscripten_import(module_name: &str, name: &str) -> Option<&'static str> {
    if name.starts_with("emscripten_") || name.starts_with("_emscripten_") {
        return Some("imports Emscripten runtime hook");
    }
    if matches!(module_name, "GOT.mem" | "GOT.func") {
        return Some("imports Emscripten dynamic linking GOT entry");
    }
    if module_name == "env" {
        if name.starts_with("__syscall_") || name.starts_with("___syscall") {
            return Some("imports Emscripten syscall runtime hook");
        }
        if name.starts_with("__cxa_") {
            return Some("imports Emscripten C++ exception runtime hook");
        }
        if matches!(
            name,
            "setTempRet0"
                | "getTempRet0"
                | "_abort_js"
                | "__resumeException"
                | "__handle_stack_overflow"
                | "__assert_fail"
                | "segfault"
                | "alignfault"
                | "__setErrNo"
        ) {
            return Some("imports Emscripten env runtime hook");
        }
        if let Some(sig) = name.strip_prefix("invoke_")
            && !sig.is_empty()
            && sig
                .bytes()
                .all(|b| matches!(b, b'v' | b'i' | b'j' | b'f' | b'd' | b'p'))
        {
            return Some("imports Emscripten JS invoke trampoline");
        }
    }
    None
}

fn classify_emscripten_export(name: &str) -> Option<&'static str> {
    if name == "__wasm_call_ctors" {
        return Some("exports Emscripten/Clang static constructor hook");
    }
    if name.starts_with("emscripten_") || name.starts_with("_emscripten_") {
        return Some("exports Emscripten runtime symbol");
    }
    if matches!(
        name,
        "stackSave" | "stackRestore" | "stackAlloc" | "setThrew" | "__wasm_apply_data_relocs"
    ) {
        return Some("exports Emscripten runtime helper");
    }
    None
}

fn classify_wasm_bindgen_import(module_name: &str, name: &str) -> Option<&'static str> {
    if name.starts_with("__wbindgen_") || name.starts_with("__wbg_") {
        return Some("imports wasm-bindgen glue symbol");
    }
    if matches!(
        module_name,
        "__wbindgen_placeholder__" | "__wbindgen_externref_xform__"
    ) {
        return Some("imports wasm-bindgen placeholder module");
    }
    None
}

fn classify_wasm_bindgen_export(name: &str) -> Option<&'static str> {
    if name.starts_with("__wbindgen_") || name.starts_with("__wbg_") {
        return Some("exports wasm-bindgen glue symbol");
    }
    None
}

fn is_canonical_realloc_name(name: &str) -> bool {
    matches!(
        name,
        "cabi_realloc" | "cabi_export_realloc" | "cabi_import_realloc"
    )
}

fn classify_canonical_export(name: &str) -> Option<&'static str> {
    if is_canonical_realloc_name(name) {
        return Some("exports Canonical ABI realloc");
    }
    if name.starts_with("cabi_post_") {
        return Some("exports Canonical ABI post-return hook");
    }
    if is_wit_core_export_name(name) {
        return Some("exports Canonical ABI WIT-named function");
    }
    None
}

fn classify_canonical_import(module_name: &str, name: &str) -> Option<&'static str> {
    if module_name == "$root" {
        return Some("imports Canonical ABI root world built-in");
    }
    if module_name.starts_with("[export]") {
        return Some("imports Canonical ABI exported resource built-in");
    }
    if is_wit_interface_name(module_name) {
        return Some("imports Canonical ABI WIT interface");
    }
    if name.starts_with("[resource-drop]")
        || name.starts_with("[resource-new]")
        || name.starts_with("[resource-rep]")
    {
        return Some("imports Canonical ABI resource intrinsic");
    }
    None
}

/// Checks whether a string looks like a WIT interface ID (`namespace:package/interface[@version]`).
pub(crate) fn is_wit_interface_name(s: &str) -> bool {
    let base = s.rsplit_once('@').map_or(s, |(left, _)| left);
    let Some((ns_pkg, iface)) = base.split_once('/') else {
        return false;
    };
    let Some((ns, pkg)) = ns_pkg.split_once(':') else {
        return false;
    };
    !ns.is_empty()
        && !pkg.is_empty()
        && !iface.is_empty()
        && !ns.contains(char::is_whitespace)
        && !pkg.contains(char::is_whitespace)
        && !iface.contains(char::is_whitespace)
}

/// Checks whether a Core export name follows the Canonical ABI `ns:pkg/iface[@ver]#item` format.
fn is_wit_core_export_name(name: &str) -> bool {
    let trimmed = name
        .strip_prefix("[async-lift]")
        .or_else(|| name.strip_prefix("[callback]"))
        .unwrap_or(name);
    if let Some((iface, item)) = trimmed.split_once('#') {
        return !item.is_empty() && is_wit_interface_name(iface);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        CoreExport, CoreImport, CoreModuleInfo, EntitySignature, FuncSignature, MemorySignature,
    };

    fn func_sig() -> EntitySignature {
        EntitySignature::Func(FuncSignature {
            type_index: 0,
            params: vec![],
            results: vec![],
        })
    }

    fn mem_sig(shared: bool) -> EntitySignature {
        EntitySignature::Memory(MemorySignature {
            initial: 1,
            maximum: None,
            memory64: false,
            shared,
            page_size_log2: None,
        })
    }

    fn make_import(module: &str, name: &str, kind: EntityKind) -> CoreImport {
        let signature = match kind {
            EntityKind::Memory => mem_sig(false),
            _ => func_sig(),
        };
        CoreImport {
            module: module.to_string(),
            name: name.to_string(),
            kind,
            index: 0,
            signature,
        }
    }

    fn make_export(name: &str, kind: EntityKind) -> CoreExport {
        CoreExport {
            name: name.to_string(),
            kind,
            index: 0,
            signature: Some(if kind == EntityKind::Memory {
                mem_sig(false)
            } else {
                func_sig()
            }),
        }
    }

    #[test]
    fn custom_core_fallback_without_false_positives() {
        let mut module = CoreModuleInfo {
            imports: vec![
                make_import("ext", "add_pair", EntityKind::Func),
                make_import("env", "memory", EntityKind::Memory),
                make_import("env", "log_write", EntityKind::Func),
            ],
            exports: vec![
                make_export("compute_pair", EntityKind::Func),
                make_export("mem", EntityKind::Memory),
            ],
            ..Default::default()
        };

        classify_core_module(&mut module);

        assert_eq!(module.abi_profiles, vec![AbiProfile::CustomCore]);
        assert!(module.abi_evidence.is_empty());
        assert_eq!(module.execution_models, vec![ExecutionModel::Library]);
    }

    #[test]
    fn coexisting_profiles_record_all_evidence_deterministically() {
        let mut module = CoreModuleInfo {
            imports: vec![
                make_import("wasi_snapshot_preview1", "fd_write", EntityKind::Func),
                make_import("env", "emscripten_notify_memory_growth", EntityKind::Func),
            ],
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("_start", EntityKind::Func),
                make_export("__wasm_call_ctors", EntityKind::Func),
                make_export("__wbindgen_malloc", EntityKind::Func),
                make_export("cabi_realloc", EntityKind::Func),
            ],
            ..Default::default()
        };

        classify_core_module(&mut module);

        assert_eq!(
            module.abi_profiles,
            vec![
                AbiProfile::WasiPreview1,
                AbiProfile::Emscripten,
                AbiProfile::WasmBindgen,
                AbiProfile::CanonicalAbi,
            ]
        );
        let symbols: Vec<&str> = module
            .abi_evidence
            .iter()
            .map(|e| e.symbol.as_str())
            .collect();
        for expected in [
            "wasi_snapshot_preview1::fd_write",
            "_start",
            "env::emscripten_notify_memory_growth",
            "__wasm_call_ctors",
            "__wbindgen_malloc",
            "cabi_realloc",
        ] {
            assert!(
                symbols.contains(&expected),
                "missing expected evidence symbol {expected} in {symbols:?}"
            );
        }
        assert_eq!(module.execution_models, vec![ExecutionModel::Command]);
    }

    #[test]
    fn reactor_with_canonical_abi_does_not_false_positive_wasi_p1() {
        let mut module = CoreModuleInfo {
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("_initialize", EntityKind::Func),
                make_export("cabi_realloc", EntityKind::Func),
                make_export("cabi_post_greet", EntityKind::Func),
            ],
            ..Default::default()
        };

        classify_core_module(&mut module);

        assert_eq!(module.abi_profiles, vec![AbiProfile::CanonicalAbi]);
        assert_eq!(module.execution_models, vec![ExecutionModel::Reactor]);
        let symbols: Vec<&str> = module
            .abi_evidence
            .iter()
            .map(|e| e.symbol.as_str())
            .collect();
        assert!(symbols.contains(&"cabi_realloc"));
        assert!(symbols.contains(&"cabi_post_greet"));
    }

    #[test]
    fn wasi_p1_threads_with_start_section_and_env_memory() {
        let mut module = CoreModuleInfo {
            has_start_section: true,
            start_function: Some(10),
            imports: vec![
                make_import("env", "memory", EntityKind::Memory),
                make_import("wasi_snapshot_preview1", "fd_write", EntityKind::Func),
                make_import("wasi_snapshot_preview1", "sched_yield", EntityKind::Func),
            ],
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("_start", EntityKind::Func),
                make_export("wasi_thread_start", EntityKind::Func),
            ],
            ..Default::default()
        };

        classify_core_module(&mut module);

        assert_eq!(module.abi_profiles, vec![AbiProfile::WasiPreview1]);
        assert_eq!(
            module.execution_models,
            vec![ExecutionModel::Command, ExecutionModel::StartSection]
        );
        let symbols: Vec<&str> = module
            .abi_evidence
            .iter()
            .map(|e| e.symbol.as_str())
            .collect();
        assert!(symbols.contains(&"wasi_snapshot_preview1::fd_write"));
        assert!(symbols.contains(&"_start"));
        assert!(symbols.contains(&"wasi_thread_start"));
    }

    #[test]
    fn wasi_p3_env_tls_and_root_imports_are_canonical_only() {
        let mut module = CoreModuleInfo {
            imports: vec![
                make_import("env", "__wasm_set_tls_base", EntityKind::Func),
                make_import("env", "__wasm_get_stack_pointer", EntityKind::Func),
                make_import("$root", "[subtask-cancel]", EntityKind::Func),
                make_import(
                    "wasi:cli/stdout@0.3.0",
                    "write-via-stream",
                    EntityKind::Func,
                ),
            ],
            exports: vec![
                make_export("cabi_realloc", EntityKind::Func),
                make_export("wasi:cli/run@0.3.0#run", EntityKind::Func),
            ],
            ..Default::default()
        };

        classify_core_module(&mut module);

        assert_eq!(module.abi_profiles, vec![AbiProfile::CanonicalAbi]);
        assert!(!module.abi_profiles.contains(&AbiProfile::Emscripten));
    }

    #[test]
    fn wasm_bindgen_and_emscripten_specific_hooks() {
        let mut wbg = CoreModuleInfo {
            imports: vec![make_import(
                "__wbindgen_placeholder__",
                "__wbg_log_1234",
                EntityKind::Func,
            )],
            exports: vec![make_export("__wbindgen_free", EntityKind::Func)],
            ..Default::default()
        };
        classify_core_module(&mut wbg);
        assert_eq!(wbg.abi_profiles, vec![AbiProfile::WasmBindgen]);

        let mut em = CoreModuleInfo {
            imports: vec![
                make_import("env", "invoke_vi", EntityKind::Func),
                make_import("env", "__cxa_throw", EntityKind::Func),
            ],
            exports: vec![make_export("stackSave", EntityKind::Func)],
            ..Default::default()
        };
        classify_core_module(&mut em);
        assert_eq!(em.abi_profiles, vec![AbiProfile::Emscripten]);
    }

    #[test]
    fn wasi_unstable_and_empty_module_execution_model() {
        let mut unstable = CoreModuleInfo {
            imports: vec![make_import("wasi_unstable", "fd_write", EntityKind::Func)],
            exports: vec![make_export("_initialize", EntityKind::Func)],
            ..Default::default()
        };
        classify_core_module(&mut unstable);
        assert_eq!(unstable.abi_profiles, vec![AbiProfile::WasiPreview1]);
        assert_eq!(unstable.execution_models, vec![ExecutionModel::Reactor]);
        let syms: Vec<&str> = unstable
            .abi_evidence
            .iter()
            .map(|e| e.symbol.as_str())
            .collect();
        assert!(syms.contains(&"wasi_unstable::fd_write"));
        assert!(syms.contains(&"_initialize"));

        let mut empty = CoreModuleInfo::default();
        classify_core_module(&mut empty);
        assert_eq!(empty.abi_profiles, vec![AbiProfile::CustomCore]);
        assert!(empty.execution_models.is_empty());
    }

    #[test]
    fn end_to_end_wat_core_module_classification() {
        let bytes = wat::parse_str(
            r#"
            (module $mixed
              (import "wasi_snapshot_preview1" "fd_write"
                (func (param i32 i32 i32 i32) (result i32)))
              (import "env" "emscripten_notify_memory_growth" (func (param i32)))
              (memory (export "memory") 1)
              (func (export "_start") nop)
              (func (export "__wasm_call_ctors") nop)
              (func (export "__wbindgen_malloc") (param i32 i32) (result i32) i32.const 0)
              (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
            )
            "#,
        )
        .expect("valid wat");

        let report = crate::analyze_bytes(&bytes).expect("analyze_bytes succeeds");
        let module = report.core_module.as_ref().expect("core module present");
        assert_eq!(
            module.abi_profiles,
            vec![
                AbiProfile::WasiPreview1,
                AbiProfile::Emscripten,
                AbiProfile::WasmBindgen,
                AbiProfile::CanonicalAbi,
            ]
        );
        assert_eq!(module.execution_models, vec![ExecutionModel::Command]);
    }
}
