use std::collections::BTreeMap;

use crate::model::{
    CoreModuleInfo, EntityKind, EntitySignature, ExecutionModel, LifecycleProfile,
    LowLevelAbiProfile, LowLevelSymbol, LowLevelSymbolCategory, MemoryEntry, MemoryOrigin,
    MemoryProfile, StackAllocatorProfile, SymbolDirection, TableSignature,
};

/// Analyzes low-level binary ABI conventions for a Core Wasm module (Issue #15).
///
/// Populates `module.low_level_abi` with:
/// - linear memory profile (`memory32` / `memory64` / `shared` / multi-memory, origin, exports),
/// - stack, TLS, allocator, and indirect function table conventions, and
/// - execution lifecycle (`Command` / `Reactor` / `StartSection` / `Library`, constructors, threads).
pub fn analyze_core_module(module: &mut CoreModuleInfo) {
    let memory = build_memory_profile(module);
    let stack_allocator = build_stack_allocator_profile(module);
    let lifecycle = build_lifecycle_profile(module);

    module.low_level_abi = LowLevelAbiProfile {
        memory,
        stack_allocator,
        lifecycle,
    };
}

fn build_memory_profile(module: &CoreModuleInfo) -> MemoryProfile {
    let mut entries: BTreeMap<u32, MemoryEntry> = BTreeMap::new();

    for (idx, sig) in module.memories.iter().enumerate() {
        let index = idx as u32;
        entries.insert(
            index,
            MemoryEntry {
                index,
                origin: MemoryOrigin::Defined,
                import_module: None,
                import_name: None,
                exported_names: Vec::new(),
                signature: sig.clone(),
            },
        );
    }

    for import in &module.imports {
        if import.kind != EntityKind::Memory {
            continue;
        }
        if let Some(entry) = entries.get_mut(&import.index) {
            entry.origin = MemoryOrigin::Imported;
            entry.import_module = Some(import.module.clone());
            entry.import_name = Some(import.name.clone());
        } else if let EntitySignature::Memory(sig) = &import.signature {
            entries.insert(
                import.index,
                MemoryEntry {
                    index: import.index,
                    origin: MemoryOrigin::Imported,
                    import_module: Some(import.module.clone()),
                    import_name: Some(import.name.clone()),
                    exported_names: Vec::new(),
                    signature: sig.clone(),
                },
            );
        }
    }

    for export in &module.exports {
        if export.kind != EntityKind::Memory {
            continue;
        }
        if let Some(entry) = entries.get_mut(&export.index) {
            if !entry.exported_names.contains(&export.name) {
                entry.exported_names.push(export.name.clone());
            }
        } else if let Some(EntitySignature::Memory(sig)) = &export.signature {
            entries.insert(
                export.index,
                MemoryEntry {
                    index: export.index,
                    origin: MemoryOrigin::Defined,
                    import_module: None,
                    import_name: None,
                    exported_names: vec![export.name.clone()],
                    signature: sig.clone(),
                },
            );
        }
    }

    let memories: Vec<MemoryEntry> = entries.into_values().collect();
    let count = memories.len();
    let has_memory32 = memories.iter().any(|m| !m.signature.memory64);
    let has_memory64 = memories.iter().any(|m| m.signature.memory64);
    let has_shared_memory = memories.iter().any(|m| m.signature.shared);
    let has_multi_memory = count > 1;

    MemoryProfile {
        count,
        memories,
        has_memory32,
        has_memory64,
        has_shared_memory,
        has_multi_memory,
    }
}

fn build_stack_allocator_profile(module: &CoreModuleInfo) -> StackAllocatorProfile {
    let mut symbols = Vec::new();

    for import in &module.imports {
        let Some(category) = classify_low_level_symbol(&import.name) else {
            continue;
        };
        symbols.push(LowLevelSymbol {
            name: import.name.clone(),
            module: Some(import.module.clone()),
            direction: SymbolDirection::Import,
            kind: import.kind,
            category,
            signature_display: import.signature.format_signature(),
            signature: Some(import.signature.clone()),
        });
    }

    for export in &module.exports {
        let Some(category) = classify_low_level_symbol(&export.name) else {
            continue;
        };
        let signature_display = export.signature.as_ref().map_or_else(
            || export.kind.as_str().to_string(),
            |s| s.format_signature(),
        );
        symbols.push(LowLevelSymbol {
            name: export.name.clone(),
            module: None,
            direction: SymbolDirection::Export,
            kind: export.kind,
            category,
            signature_display,
            signature: export.signature.clone(),
        });
    }

    StackAllocatorProfile { symbols }
}

fn classify_low_level_symbol(name: &str) -> Option<LowLevelSymbolCategory> {
    match name {
        "__stack_pointer" | "__data_end" | "__heap_base" | "__stack_low" | "__stack_high" => {
            Some(LowLevelSymbolCategory::Stack)
        }
        "__tls_base" | "__tls_size" | "__tls_align" => Some(LowLevelSymbolCategory::Tls),
        "__indirect_function_table" => Some(LowLevelSymbolCategory::IndirectTable),
        "cabi_realloc"
        | "cabi_export_realloc"
        | "cabi_import_realloc"
        | "malloc"
        | "free"
        | "realloc"
        | "calloc"
        | "__wbindgen_malloc"
        | "__wbindgen_realloc"
        | "__wbindgen_free" => Some(LowLevelSymbolCategory::Allocator),
        _ => None,
    }
}

fn build_lifecycle_profile(module: &CoreModuleInfo) -> LifecycleProfile {
    let mut has_command_entry = false;
    let mut has_reactor_init = false;
    let mut has_ctors = false;
    let mut has_dtors = false;
    let mut has_thread_start = false;
    let mut has_non_realloc_func_export = false;
    let mut has_indirect_function_table = false;
    let mut indirect_table: Option<TableSignature> = None;

    for export in &module.exports {
        match export.kind {
            EntityKind::Func => {
                match export.name.as_str() {
                    "_start" => has_command_entry = true,
                    "_initialize" => has_reactor_init = true,
                    "__wasm_call_ctors" => has_ctors = true,
                    "__wasm_call_dtors" => has_dtors = true,
                    "wasi_thread_start" => has_thread_start = true,
                    _ => {}
                }
                if !is_canonical_realloc_name(&export.name) {
                    has_non_realloc_func_export = true;
                }
            }
            EntityKind::Table if export.name == "__indirect_function_table" => {
                has_indirect_function_table = true;
                indirect_table = match &export.signature {
                    Some(EntitySignature::Table(sig)) => Some(sig.clone()),
                    _ => module.tables.get(export.index as usize).cloned(),
                };
            }
            _ => {}
        }
    }

    if !has_indirect_function_table {
        for import in &module.imports {
            if import.kind == EntityKind::Table && import.name == "__indirect_function_table" {
                has_indirect_function_table = true;
                indirect_table = match &import.signature {
                    EntitySignature::Table(sig) => Some(sig.clone()),
                    _ => module.tables.get(import.index as usize).cloned(),
                };
                break;
            }
        }
    }

    let mut execution_models = Vec::new();
    if has_command_entry {
        execution_models.push(ExecutionModel::Command);
    }
    if has_reactor_init {
        execution_models.push(ExecutionModel::Reactor);
    }
    if module.has_start_section {
        execution_models.push(ExecutionModel::StartSection);
    }
    if execution_models.is_empty() && has_non_realloc_func_export {
        execution_models.push(ExecutionModel::Library);
    }

    LifecycleProfile {
        execution_models,
        has_start_section: module.has_start_section,
        start_function: module.start_function,
        has_command_entry,
        has_reactor_init,
        has_ctors,
        has_dtors,
        has_thread_start,
        has_indirect_function_table,
        indirect_table,
    }
}

fn is_canonical_realloc_name(name: &str) -> bool {
    matches!(
        name,
        "cabi_realloc" | "cabi_export_realloc" | "cabi_import_realloc"
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::analyze_bytes;
    use crate::model::{AnalysisReport, FuncSignature, GlobalSignature, MemorySignature};

    #[test]
    fn analyzes_reactor_fixture_with_memory64_multi_memory_stack_and_indirect_table() {
        let wat_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root")
            .join("fixtures/cases/03-core-reactor-lowlevel/module.wat");
        let wasm = wat::parse_file(&wat_path).expect("parse 03-core-reactor-lowlevel wat");

        let report = analyze_bytes(&wasm).expect("analyze_bytes succeeds");
        let module = report.core_module.as_ref().expect("core module");
        let ll = &module.low_level_abi;

        // Linear memory profile
        assert_eq!(ll.memory.count, 2);
        assert!(ll.memory.has_memory32);
        assert!(ll.memory.has_memory64);
        assert!(!ll.memory.has_shared_memory);
        assert!(ll.memory.has_multi_memory);
        assert_eq!(ll.memory.memories.len(), 2);

        let m0 = &ll.memory.memories[0];
        assert_eq!(m0.index, 0);
        assert_eq!(m0.origin, MemoryOrigin::Defined);
        assert_eq!(m0.import_module, None);
        assert_eq!(m0.import_name, None);
        assert_eq!(m0.exported_names, vec!["memory"]);
        assert_eq!(
            m0.signature,
            MemorySignature {
                initial: 1,
                maximum: Some(4),
                memory64: false,
                shared: false,
                page_size_log2: None,
            }
        );

        let m1 = &ll.memory.memories[1];
        assert_eq!(m1.index, 1);
        assert_eq!(m1.origin, MemoryOrigin::Defined);
        assert_eq!(m1.exported_names, vec!["memory64"]);
        assert_eq!(
            m1.signature,
            MemorySignature {
                initial: 1,
                maximum: Some(2),
                memory64: true,
                shared: false,
                page_size_log2: None,
            }
        );

        // Stack & allocator conventions
        let names = ll.all_symbol_names();
        for expected in [
            "__stack_pointer",
            "__data_end",
            "__heap_base",
            "cabi_realloc",
            "__indirect_function_table",
        ] {
            assert!(
                names.contains(&expected),
                "missing expected symbol {expected} in {names:?}"
            );
        }

        let sp = ll
            .stack_allocator
            .symbols
            .iter()
            .find(|s| s.name == "__stack_pointer")
            .expect("__stack_pointer symbol");
        assert_eq!(sp.direction, SymbolDirection::Export);
        assert_eq!(sp.module, None);
        assert_eq!(sp.kind, EntityKind::Global);
        assert_eq!(sp.category, LowLevelSymbolCategory::Stack);
        assert_eq!(sp.signature_display, "global (mut i32)");
        assert_eq!(
            sp.signature,
            Some(EntitySignature::Global(GlobalSignature {
                value_type: "i32".to_string(),
                mutable: true,
                shared: false,
            }))
        );

        let realloc = ll
            .stack_allocator
            .symbols
            .iter()
            .find(|s| s.name == "cabi_realloc")
            .expect("cabi_realloc symbol");
        assert_eq!(realloc.direction, SymbolDirection::Export);
        assert_eq!(realloc.kind, EntityKind::Func);
        assert_eq!(realloc.category, LowLevelSymbolCategory::Allocator);
        assert_eq!(realloc.signature_display, "(i32, i32, i32, i32) -> i32");

        // Execution lifecycle
        assert_eq!(ll.lifecycle.execution_models, vec![ExecutionModel::Reactor]);
        assert!(!ll.lifecycle.has_start_section);
        assert_eq!(ll.lifecycle.start_function, None);
        assert!(!ll.lifecycle.has_command_entry);
        assert!(ll.lifecycle.has_reactor_init);
        assert!(!ll.lifecycle.has_ctors);
        assert!(!ll.lifecycle.has_dtors);
        assert!(!ll.lifecycle.has_thread_start);
        assert!(ll.lifecycle.has_indirect_function_table);
        assert_eq!(
            ll.lifecycle.indirect_table,
            Some(TableSignature {
                element_type: "funcref".to_string(),
                initial: 4,
                maximum: None,
                table64: false,
                shared: false,
            })
        );
    }

    #[test]
    fn analyzes_command_with_start_section_imported_reexported_shared_memory_and_ctors() {
        let wasm = wat::parse_str(
            r#"
            (module
              (import "env" "memory" (memory $shared_mem 17 16384 shared))
              (import "wasi_snapshot_preview1" "sched_yield" (func (result i32)))
              (func $init_mem nop)
              (start $init_mem)
              (export "memory" (memory $shared_mem))
              (func (export "_start") nop)
              (func (export "wasi_thread_start") (param i32 i32) nop)
              (func (export "__wasm_call_ctors") nop)
              (func (export "__wasm_call_dtors") nop)
            )
            "#,
        )
        .expect("valid wat");

        let report = analyze_bytes(&wasm).expect("analyze_bytes succeeds");
        let module = report.core_module.as_ref().expect("core module");
        let ll = &module.low_level_abi;

        assert_eq!(ll.memory.count, 1);
        assert!(ll.memory.has_memory32);
        assert!(!ll.memory.has_memory64);
        assert!(ll.memory.has_shared_memory);
        assert!(!ll.memory.has_multi_memory);

        let mem = &ll.memory.memories[0];
        assert_eq!(mem.index, 0);
        assert_eq!(mem.origin, MemoryOrigin::Imported);
        assert_eq!(mem.import_module.as_deref(), Some("env"));
        assert_eq!(mem.import_name.as_deref(), Some("memory"));
        assert_eq!(mem.exported_names, vec!["memory"]);
        assert_eq!(mem.signature.initial, 17);
        assert_eq!(mem.signature.maximum, Some(16384));
        assert!(mem.signature.shared);
        assert!(!mem.signature.memory64);

        assert_eq!(
            ll.lifecycle.execution_models,
            vec![ExecutionModel::Command, ExecutionModel::StartSection]
        );
        assert!(ll.lifecycle.has_start_section);
        assert_eq!(ll.lifecycle.start_function, Some(1));
        assert!(ll.lifecycle.has_command_entry);
        assert!(!ll.lifecycle.has_reactor_init);
        assert!(ll.lifecycle.has_ctors);
        assert!(ll.lifecycle.has_dtors);
        assert!(ll.lifecycle.has_thread_start);
        assert!(!ll.lifecycle.has_indirect_function_table);
        assert_eq!(ll.lifecycle.indirect_table, None);
    }

    #[test]
    fn analyzes_imported_and_exported_stack_tls_allocator_and_indirect_table_symbols() {
        let wasm = wat::parse_str(
            r#"
            (module
              (import "env" "__stack_pointer" (global (mut i32)))
              (import "env" "__tls_base" (global (mut i32)))
              (import "env" "__tls_size" (global i32))
              (import "env" "__tls_align" (global i32))
              (import "env" "__indirect_function_table" (table 2 10 funcref))
              (import "env" "malloc" (func (param i32) (result i32)))
              (import "env" "free" (func (param i32)))

              (global (export "__stack_low") i32 (i32.const 1024))
              (global (export "__stack_high") i32 (i32.const 65536))
              (func (export "realloc") (param i32 i32) (result i32) i32.const 0)
              (func (export "calloc") (param i32 i32) (result i32) i32.const 0)
              (func (export "__wbindgen_malloc") (param i32 i32) (result i32) i32.const 0)
              (func (export "__wbindgen_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
              (func (export "__wbindgen_free") (param i32 i32 i32) nop)
            )
            "#,
        )
        .expect("valid wat");

        let report = analyze_bytes(&wasm).expect("analyze_bytes succeeds");
        let ll = &report
            .core_module
            .as_ref()
            .expect("core module")
            .low_level_abi;

        assert_eq!(
            ll.stack_allocator
                .symbols_by_category(LowLevelSymbolCategory::Stack)
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["__stack_pointer", "__stack_low", "__stack_high"]
        );
        assert_eq!(
            ll.stack_allocator
                .symbols_by_category(LowLevelSymbolCategory::Tls)
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["__tls_base", "__tls_size", "__tls_align"]
        );
        assert_eq!(
            ll.stack_allocator
                .symbols_by_category(LowLevelSymbolCategory::IndirectTable)
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["__indirect_function_table"]
        );
        assert_eq!(
            ll.stack_allocator
                .symbols_by_category(LowLevelSymbolCategory::Allocator)
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "malloc",
                "free",
                "realloc",
                "calloc",
                "__wbindgen_malloc",
                "__wbindgen_realloc",
                "__wbindgen_free",
            ]
        );

        let malloc = ll
            .stack_allocator
            .symbols
            .iter()
            .find(|s| s.name == "malloc")
            .expect("malloc");
        assert_eq!(malloc.direction, SymbolDirection::Import);
        assert_eq!(malloc.module.as_deref(), Some("env"));
        assert_eq!(malloc.kind, EntityKind::Func);
        assert_eq!(malloc.signature_display, "(i32) -> i32");
        assert_eq!(
            malloc.signature,
            Some(EntitySignature::Func(FuncSignature {
                type_index: 0,
                params: vec!["i32".to_string()],
                results: vec!["i32".to_string()],
            }))
        );

        let free = ll
            .stack_allocator
            .symbols
            .iter()
            .find(|s| s.name == "free")
            .expect("free");
        assert_eq!(free.direction, SymbolDirection::Import);
        assert_eq!(free.signature_display, "(i32)");

        // Imported __indirect_function_table should also populate lifecycle fields
        assert!(ll.lifecycle.has_indirect_function_table);
        assert_eq!(
            ll.lifecycle.indirect_table,
            Some(TableSignature {
                element_type: "funcref".to_string(),
                initial: 2,
                maximum: Some(10),
                table64: false,
                shared: false,
            })
        );
    }

    #[test]
    fn analyzes_library_empty_and_memory64_only_modules() {
        let lib_wasm = wat::parse_str(
            r#"
            (module
              (memory $m64 i64 2 8)
              (export "memory" (memory $m64))
              (export "memory_alias" (memory $m64))
              (func (export "add") (param i32 i32) (result i32)
                local.get 0
                local.get 1
                i32.add)
            )
            "#,
        )
        .expect("valid wat");
        let report = analyze_bytes(&lib_wasm).expect("analyze_bytes succeeds");
        let ll = &report
            .core_module
            .as_ref()
            .expect("core module")
            .low_level_abi;

        assert_eq!(ll.memory.count, 1);
        assert!(!ll.memory.has_memory32);
        assert!(ll.memory.has_memory64);
        assert!(!ll.memory.has_shared_memory);
        assert!(!ll.memory.has_multi_memory);
        assert_eq!(
            ll.memory.memories[0].exported_names,
            vec!["memory", "memory_alias"]
        );
        assert_eq!(ll.lifecycle.execution_models, vec![ExecutionModel::Library]);
        assert!(ll.stack_allocator.symbols.is_empty());

        let empty_wasm = wat::parse_str("(module)").expect("valid empty wat");
        let empty_report = analyze_bytes(&empty_wasm).expect("analyze empty");
        let empty_ll = &empty_report
            .core_module
            .as_ref()
            .expect("core module")
            .low_level_abi;
        assert_eq!(empty_ll.memory.count, 0);
        assert!(!empty_ll.memory.has_memory32);
        assert!(!empty_ll.memory.has_memory64);
        assert!(!empty_ll.memory.has_shared_memory);
        assert!(!empty_ll.memory.has_multi_memory);
        assert!(empty_ll.lifecycle.execution_models.is_empty());
        assert!(empty_ll.all_symbol_names().is_empty());
    }

    #[test]
    fn json_round_trip_and_missing_field_default_deserialization() {
        let wasm = wat::parse_str(
            r#"
            (module
              (import "env" "memory" (memory 1 4 shared))
              (memory i64 1 2)
              (table (export "__indirect_function_table") 4 funcref)
              (global (export "__stack_pointer") (mut i32) (i32.const 65536))
              (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
              (func (export "_initialize") nop)
              (export "memory" (memory 0))
            )
            "#,
        )
        .expect("valid wat");

        let report = analyze_bytes(&wasm).expect("analyze_bytes succeeds");
        let json = serde_json::to_string_pretty(&report).expect("serialize report");
        let decoded: AnalysisReport = serde_json::from_str(&json).expect("deserialize report");
        assert_eq!(decoded, report);

        // Verify serde(default) compatibility when `low_level_abi` is omitted from JSON
        let mut value: serde_json::Value =
            serde_json::to_value(report.core_module.as_ref().expect("core module"))
                .expect("to_value");
        value
            .as_object_mut()
            .expect("core module object")
            .remove("low_level_abi");
        let legacy: CoreModuleInfo =
            serde_json::from_value(value).expect("deserialize without low_level_abi");
        assert_eq!(legacy.low_level_abi, LowLevelAbiProfile::default());
    }

    #[test]
    fn reexported_indirect_table_deduplicates_names_and_component_modules_are_analyzed() {
        let wasm = wat::parse_str(
            r#"
            (component
              (core module $m0
                (import "env" "__indirect_function_table" (table $t 4 16 funcref))
                (export "__indirect_function_table" (table $t))
                (memory (export "memory") 1 4)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
              )
              (core module $m1
                (memory (export "memory") 1 4 shared)
                (func (export "_initialize") nop)
              )
            )
            "#,
        )
        .expect("valid component wat");

        let report = analyze_bytes(&wasm).expect("analyze component");
        let modules = report.all_core_modules();
        assert_eq!(modules.len(), 2);

        let ll0 = &modules[0].low_level_abi;
        assert_eq!(ll0.memory.count, 1);
        assert!(!ll0.memory.has_shared_memory);
        assert!(ll0.lifecycle.has_indirect_function_table);
        assert_eq!(
            ll0.lifecycle.indirect_table,
            Some(TableSignature {
                element_type: "funcref".to_string(),
                initial: 4,
                maximum: Some(16),
                table64: false,
                shared: false,
            })
        );
        // Both import and export entries are recorded, while all_symbol_names deduplicates.
        assert_eq!(
            ll0.stack_allocator
                .symbols_by_category(LowLevelSymbolCategory::IndirectTable)
                .len(),
            2
        );
        assert_eq!(
            ll0.all_symbol_names(),
            vec!["__indirect_function_table", "cabi_realloc"]
        );

        let ll1 = &modules[1].low_level_abi;
        assert_eq!(ll1.memory.count, 1);
        assert!(ll1.memory.has_shared_memory);
        assert_eq!(
            ll1.lifecycle.execution_models,
            vec![ExecutionModel::Reactor]
        );
        assert!(ll1.lifecycle.has_reactor_init);

        // Verify Display / as_str formatting of new enums
        assert_eq!(MemoryOrigin::Imported.to_string(), "imported");
        assert_eq!(MemoryOrigin::Defined.to_string(), "defined");
        assert_eq!(LowLevelSymbolCategory::Stack.to_string(), "stack");
        assert_eq!(LowLevelSymbolCategory::Allocator.to_string(), "allocator");
        assert_eq!(
            LowLevelSymbolCategory::IndirectTable.to_string(),
            "indirect-table"
        );
        assert_eq!(LowLevelSymbolCategory::Tls.to_string(), "tls");
        assert_eq!(SymbolDirection::Import.to_string(), "import");
        assert_eq!(SymbolDirection::Export.to_string(), "export");
    }
}
