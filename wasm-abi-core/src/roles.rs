use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::model::{
    AdapterSubtype, BoundaryScope, ComponentNode, CoreModuleInfo, EntityKind, EvidenceConfidence,
    LogicalWitRelation, ModuleRole, ModuleRoleInfo, ModuleWitInterface, RoleEvidence, WiringEdge,
    WiringSource, WitDirection, WitInterfaceId,
};

/// Classifies Core module roles (`user`, `adapter`, `shim`, `resource-helper`) and traces
/// logical module-to-WIT relationships across adapter/shim layers (Issue #12).
///
/// Processes `node` and recursively processes `node.nested_components`.
pub fn classify_component_roles(node: &mut ComponentNode) {
    classify_single_component(node);

    for nested in &mut node.nested_components {
        classify_component_roles(nested);
    }
}

fn classify_single_component(node: &mut ComponentNode) {
    let lifted_modules = collect_lifted_module_indices(node);
    let canonical_mem_holders = collect_canonical_memory_holder_indices(node);
    let p1_providers = collect_wasi_p1_provider_indices(node);
    let internal_providers = collect_internal_provider_indices(node);
    let fixup_targets = collect_table_fixup_links(node);

    // First pass: classify each core module's role and collect structured evidence.
    let mut classified: Vec<ModuleRoleInfo> = Vec::with_capacity(node.core_modules.len());
    for module in &node.core_modules {
        let info = classify_module_role(
            module,
            node,
            &lifted_modules,
            &canonical_mem_holders,
            &p1_providers,
            &internal_providers,
            &fixup_targets,
        );
        classified.push(info);
    }

    for (module, role_info) in node.core_modules.iter_mut().zip(classified) {
        module.role = Some(role_info);
    }

    // Second pass: trace logical user-module-to-WIT relations across adapters, shims,
    // and resource helpers.
    let relations = trace_logical_wit_relations(node, &fixup_targets);
    attach_logical_wit_to_user_modules(node, &relations);
    node.logical_wit_relations = relations;
}

/// Indices of Core modules whose functions are lifted to Component exports or directly referenced
/// as a `ComponentExport`'s source module.
fn collect_lifted_module_indices(node: &ComponentNode) -> BTreeSet<u32> {
    let mut lifted = BTreeSet::new();
    for op in &node.canonical_ops {
        if op.op == "lift"
            && let Some(core_func) = &op.core_func
            && let Some(idx) = core_func.module_index
        {
            lifted.insert(idx);
        }
    }
    for exp in &node.exports {
        if let Some(path) = &exp.source_module_path
            && let Some(m) = node.core_modules.iter().find(|m| m.path == *path)
        {
            lifted.insert(m.index);
        }
    }
    lifted
}

/// Indices of Core modules referenced by `canon lower`/`lift` options as memory or realloc holders.
fn collect_canonical_memory_holder_indices(node: &ComponentNode) -> BTreeSet<u32> {
    let mut holders = BTreeSet::new();
    for op in &node.canonical_ops {
        if let Some(mem) = &op.options.memory
            && let Some(idx) = mem.module_index
        {
            holders.insert(idx);
        }
        if let Some(realloc) = &op.options.realloc
            && let Some(idx) = realloc.module_index
        {
            holders.insert(idx);
        }
    }
    holders
}

/// Maps Core module index -> consumer Core module indices for modules supplying
/// `wasi_snapshot_preview1` or `wasi_unstable` imports in the wiring graph.
fn collect_wasi_p1_provider_indices(node: &ComponentNode) -> BTreeMap<u32, BTreeSet<u32>> {
    let mut providers: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for edge in &node.wiring.edges {
        if matches!(
            edge.import_module.as_str(),
            "wasi_snapshot_preview1" | "wasi_unstable"
        ) && let WiringSource::CoreModuleExport { module_index, .. } = &edge.source
        {
            providers
                .entry(*module_index)
                .or_default()
                .insert(edge.target_module_index);
        }
    }
    providers
}

/// Indices of Core modules whose exports are wired into at least one other Core module.
fn collect_internal_provider_indices(node: &ComponentNode) -> BTreeSet<u32> {
    let mut providers = BTreeSet::new();
    for edge in &node.wiring.edges {
        if let WiringSource::CoreModuleExport { module_index, .. } = &edge.source
            && *module_index != edge.target_module_index
        {
            providers.insert(*module_index);
        }
    }
    providers
}

/// Maps trampoline shim module index -> fixup module indices that patch its `$imports` table.
fn collect_table_fixup_links(node: &ComponentNode) -> BTreeMap<u32, BTreeSet<u32>> {
    let mut links: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for edge in &node.wiring.edges {
        if let WiringSource::CoreModuleExport {
            module_index,
            export_name,
            ..
        } = &edge.source
            && (export_name == "$imports"
                || edge.import_name.as_deref() == Some("$imports")
                || edge.import_module == "shim")
            && *module_index != edge.target_module_index
        {
            links
                .entry(*module_index)
                .or_default()
                .insert(edge.target_module_index);
        }
    }
    links
}

fn classify_module_role(
    module: &CoreModuleInfo,
    node: &ComponentNode,
    lifted_modules: &BTreeSet<u32>,
    canonical_mem_holders: &BTreeSet<u32>,
    p1_providers: &BTreeMap<u32, BTreeSet<u32>>,
    internal_providers: &BTreeSet<u32>,
    fixup_targets: &BTreeMap<u32, BTreeSet<u32>>,
) -> ModuleRoleInfo {
    // 1. Check Adapter (WASI Preview 1 adapter) first — real WASI P1 adapters can lift
    //    `wasi:cli/run#run` themselves, so adapter detection must precede shim/user checks.
    if let Some(adapter_info) = detect_adapter(module, node, p1_providers) {
        return adapter_info;
    }

    // 2. Check Resource Helper.
    if let Some(resource_info) = detect_resource_helper(module, node, lifted_modules) {
        return resource_info;
    }

    // 3. Check Shim / Trampoline / Fixup / Canonical Memory Holder.
    if let Some(shim_info) = detect_shim(
        module,
        node,
        lifted_modules,
        canonical_mem_holders,
        internal_providers,
        fixup_targets,
    ) {
        return shim_info;
    }

    // 4. Safe default: User module.
    classify_as_user(module, lifted_modules)
}

fn detect_adapter(
    module: &CoreModuleInfo,
    node: &ComponentNode,
    p1_providers: &BTreeMap<u32, BTreeSet<u32>>,
) -> Option<ModuleRoleInfo> {
    let mut evidence = Vec::new();
    let mut producer_subtype: Option<AdapterSubtype> = None;

    // Deterministic signal 1: `producers` metadata containing `wit-component:adapter` or similar.
    for field in &module.producers {
        for entry in &field.entries {
            let lower = entry.name.to_ascii_lowercase();
            if lower.starts_with("wit-component:adapter")
                || lower.contains("preview1-component-adapter")
                || lower.contains("wasi_snapshot_preview1")
                || lower.contains("p1-adapter")
            {
                evidence.push(RoleEvidence {
                    confidence: EvidenceConfidence::Deterministic,
                    signal: "producers-adapter-metadata".to_string(),
                    detail: format!(
                        "producers {} contains {}={}",
                        field.field, entry.name, entry.version
                    ),
                });
                if lower.contains("command") {
                    producer_subtype = Some(AdapterSubtype::Command);
                } else if lower.contains("reactor") {
                    producer_subtype = Some(AdapterSubtype::Reactor);
                } else if lower.contains("proxy") {
                    producer_subtype = Some(AdapterSubtype::Proxy);
                }
            }
        }
    }

    // Deterministic signal 2: wired as a provider of `wasi_snapshot_preview1` / `wasi_unstable`
    // imports to another Core module inside this Component.
    let consumers = p1_providers.get(&module.index);
    if let Some(consumer_set) = consumers
        && !consumer_set.is_empty()
    {
        let consumer_list: Vec<String> = consumer_set
            .iter()
            .map(|idx| format!("module[{idx}]"))
            .collect();
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "wasi-p1-import-provider".to_string(),
            detail: format!(
                "supplies wasi_snapshot_preview1/wasi_unstable imports to {}",
                consumer_list.join(", ")
            ),
        });
    }

    // Heuristic signal: exports known WASI Preview 1 syscall functions without itself importing
    // `wasi_snapshot_preview1` or exporting `_start`.
    let exported_p1_funcs: Vec<&str> = module
        .exports
        .iter()
        .filter(|e| e.kind == EntityKind::Func && is_wasi_p1_syscall_name(&e.name))
        .map(|e| e.name.as_str())
        .collect();
    let imports_p1 = module.imports.iter().any(|i| {
        matches!(
            i.module.as_str(),
            "wasi_snapshot_preview1" | "wasi_unstable"
        )
    });
    let exports_start = module
        .exports
        .iter()
        .any(|e| e.kind == EntityKind::Func && e.name == "_start");

    if !exported_p1_funcs.is_empty() && !imports_p1 && !exports_start {
        if !evidence.is_empty() || exported_p1_funcs.len() >= 2 {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Heuristic,
                signal: "wasi-p1-syscall-exports".to_string(),
                detail: format!(
                    "exports WASI Preview 1 functions: {}",
                    exported_p1_funcs.join(", ")
                ),
            });
        } else if module
            .name
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains("adapter"))
        {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Heuristic,
                signal: "adapter-name-and-p1-export".to_string(),
                detail: format!(
                    "module name indicates adapter and exports {}",
                    exported_p1_funcs.join(", ")
                ),
            });
        }
    }

    if evidence.is_empty() {
        return None;
    }

    let subtype = infer_adapter_subtype(module, node, consumers, producer_subtype, &mut evidence);

    Some(ModuleRoleInfo {
        role: ModuleRole::Adapter,
        adapter_subtype: Some(subtype),
        evidence,
    })
}

fn infer_adapter_subtype(
    module: &CoreModuleInfo,
    node: &ComponentNode,
    consumers: Option<&BTreeSet<u32>>,
    producer_subtype: Option<AdapterSubtype>,
    evidence: &mut Vec<RoleEvidence>,
) -> AdapterSubtype {
    if let Some(st) = producer_subtype {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "adapter-subtype-producer".to_string(),
            detail: format!("producer metadata specifies {} adapter", st.as_str()),
        });
        return st;
    }

    // Check component/module WIT interfaces for proxy (wasi:http) vs command (wasi:cli/run) cues.
    let all_iface_names: Vec<&str> = node
        .wit_interfaces
        .iter()
        .map(|w| w.id.raw.as_str())
        .chain(module.wit_interfaces.iter().map(|w| w.id.raw.as_str()))
        .collect();

    if all_iface_names
        .iter()
        .any(|id| id.starts_with("wasi:http/incoming-handler"))
    {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Heuristic,
            signal: "adapter-subtype-wit".to_string(),
            detail: "component exposes wasi:http/incoming-handler (proxy world)".to_string(),
        });
        return AdapterSubtype::Proxy;
    }

    // Inspect consumer core modules fed by this adapter for `_start` vs `_initialize`.
    if let Some(consumer_indices) = consumers {
        let mut consumer_has_start = false;
        let mut consumer_has_initialize = false;
        for &idx in consumer_indices {
            if let Some(consumer) = node.core_modules.iter().find(|m| m.index == idx) {
                if consumer
                    .exports
                    .iter()
                    .any(|e| e.kind == EntityKind::Func && e.name == "_start")
                {
                    consumer_has_start = true;
                }
                if consumer
                    .exports
                    .iter()
                    .any(|e| e.kind == EntityKind::Func && e.name == "_initialize")
                {
                    consumer_has_initialize = true;
                }
            }
        }
        if consumer_has_start {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Heuristic,
                signal: "adapter-subtype-consumer".to_string(),
                detail: "wired consumer module exports `_start` (command world)".to_string(),
            });
            return AdapterSubtype::Command;
        }
        if consumer_has_initialize {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Heuristic,
                signal: "adapter-subtype-consumer".to_string(),
                detail: "wired consumer module exports `_initialize` (reactor world)".to_string(),
            });
            return AdapterSubtype::Reactor;
        }
    }

    // Check adapter's own exports for `wasi:cli/run` or `_initialize`.
    if module
        .exports
        .iter()
        .any(|e| e.name.contains("wasi:cli/run"))
        || all_iface_names
            .iter()
            .any(|id| id.starts_with("wasi:cli/run"))
    {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Heuristic,
            signal: "adapter-subtype-wit".to_string(),
            detail: "associated with wasi:cli/run interface (command world)".to_string(),
        });
        return AdapterSubtype::Command;
    }

    if module
        .exports
        .iter()
        .any(|e| e.kind == EntityKind::Func && e.name == "_initialize")
    {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Heuristic,
            signal: "adapter-subtype-export".to_string(),
            detail: "adapter exports `_initialize` (reactor world)".to_string(),
        });
        return AdapterSubtype::Reactor;
    }

    AdapterSubtype::Unknown
}

fn detect_resource_helper(
    module: &CoreModuleInfo,
    node: &ComponentNode,
    lifted_modules: &BTreeSet<u32>,
) -> Option<ModuleRoleInfo> {
    // A user module with lifted exports or entry points is not a resource helper.
    if lifted_modules.contains(&module.index) || has_entry_point_export(module) {
        return None;
    }

    let incoming_edges: Vec<&WiringEdge> = node
        .wiring
        .edges
        .iter()
        .filter(|e| e.target_module_index == module.index)
        .collect();

    let all_incoming_are_resource_ops = !incoming_edges.is_empty()
        && incoming_edges.iter().all(|e| {
            matches!(
                &e.source,
                WiringSource::CanonicalOp { op_name, .. } if op_name.starts_with("resource.")
            )
        });

    let all_imports_are_resource_intrinsics = !module.imports.is_empty()
        && module.imports.iter().all(|i| {
            i.name.starts_with("[resource-drop]")
                || i.name.starts_with("[resource-new]")
                || i.name.starts_with("[resource-rep]")
                || i.name.starts_with("[dtor]")
        });

    let all_exports_are_resource_helpers = !module.exports.is_empty()
        && module.exports.iter().all(|e| {
            e.kind == EntityKind::Func
                && (e.name.starts_with("[resource-drop]")
                    || e.name.starts_with("[resource-new]")
                    || e.name.starts_with("[resource-rep]")
                    || e.name.starts_with("[dtor]")
                    || e.name.contains("resource_drop")
                    || e.name.contains("resource_new")
                    || e.name.contains("resource_rep"))
        });

    let mut evidence = Vec::new();
    if all_incoming_are_resource_ops && module.memories.is_empty() {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "resource-op-only-wiring".to_string(),
            detail: "all incoming wiring edges are canonical resource.* intrinsics".to_string(),
        });
    }
    if all_imports_are_resource_intrinsics || all_exports_are_resource_helpers {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Heuristic,
            signal: "resource-intrinsic-surface".to_string(),
            detail: "module imports/exports are restricted to resource lifecycle helpers"
                .to_string(),
        });
    }

    if evidence.is_empty() {
        return None;
    }

    Some(ModuleRoleInfo {
        role: ModuleRole::ResourceHelper,
        adapter_subtype: None,
        evidence,
    })
}

fn detect_shim(
    module: &CoreModuleInfo,
    node: &ComponentNode,
    lifted_modules: &BTreeSet<u32>,
    canonical_mem_holders: &BTreeSet<u32>,
    internal_providers: &BTreeSet<u32>,
    fixup_targets: &BTreeMap<u32, BTreeSet<u32>>,
) -> Option<ModuleRoleInfo> {
    // Guard: never classify a module exporting `_start` / `_initialize` as a shim.
    if has_entry_point_export(module) {
        return None;
    }

    let mut evidence = Vec::new();

    // Pattern A (Deterministic): `wit-component` indirect-call trampoline shim.
    // Exports a table named `$imports` (or `$tables`) alongside numeric forwarding trampolines
    // (`"0"`, `"1"`, ...) and optional `$`-prefixed synthetic helpers (e.g. `$get-tls-base`,
    // `$set-tls-base` in WASI 0.3).
    let exports_imports_table = module
        .exports
        .iter()
        .any(|e| e.kind == EntityKind::Table && matches!(e.name.as_str(), "$imports" | "$tables"));
    let other_exports_are_trampoline_funcs = module
        .exports
        .iter()
        .filter(|e| {
            !(e.kind == EntityKind::Table && matches!(e.name.as_str(), "$imports" | "$tables"))
        })
        .all(|e| {
            e.kind == EntityKind::Func
                && (e.name.chars().all(|c| c.is_ascii_digit()) || e.name.starts_with('$'))
        });

    if exports_imports_table && other_exports_are_trampoline_funcs && !has_language_producer(module)
    {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "wit-component-trampoline-table".to_string(),
            detail:
                "exports `$imports` function table with numeric/synthetic forwarding trampolines"
                    .to_string(),
        });
        if fixup_targets.contains_key(&module.index) {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Deterministic,
                signal: "table-patched-by-fixup".to_string(),
                detail: "table is populated by a companion fixup module".to_string(),
            });
        }
        return Some(ModuleRoleInfo {
            role: ModuleRole::Shim,
            adapter_subtype: None,
            evidence,
        });
    }

    // Pattern B (Deterministic): `wit-component` table-fixup / WASI 0.3 async task-hook shim.
    // Imports a `$imports` table (from `"shim"`) and either has 0 exports (WASI 0.2 fixup) or
    // imports `"actual"` slots and exports synthetic task-hook wrappers such as `hook0`/`hook1`
    // (WASI 0.3 async fixup, which `canon lift` may lift directly). Checked before the
    // `lifted_modules` guard because WASI 0.3 lifts `hook0` through the fixup shim.
    let imports_shim_table = module
        .imports
        .iter()
        .any(|i| i.kind == EntityKind::Table && (i.name == "$imports" || i.module == "shim"));
    let imports_actual_slots = module
        .imports
        .iter()
        .any(|i| i.kind == EntityKind::Func && i.module == "actual");
    let exports_are_synthetic_hooks = !module.exports.is_empty()
        && module.exports.iter().all(|e| {
            e.kind == EntityKind::Func
                && (e.name.starts_with('$')
                    || e.name.strip_prefix("hook").is_some_and(|rest| {
                        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                    }))
        });

    if imports_shim_table
        && !has_language_producer(module)
        && (module.exports.is_empty()
            || (imports_actual_slots
                && (has_wit_component_only_producer(module) || exports_are_synthetic_hooks)))
    {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "wit-component-fixup-module".to_string(),
            detail: if module.exports.is_empty() && imports_actual_slots {
                "zero-export fixup module populating shim `$imports` table with lowered functions"
                    .to_string()
            } else if module.exports.is_empty() {
                "zero-export fixup module patching shim table".to_string()
            } else {
                "fixup/task-hook shim populating `$imports` table and wrapping async task hooks"
                    .to_string()
            },
        });
        return Some(ModuleRoleInfo {
            role: ModuleRole::Shim,
            adapter_subtype: None,
            evidence,
        });
    }

    // Guard for remaining heuristic/memory-holder shim patterns: never classify a module with
    // lifted Component exports as a shim.
    if lifted_modules.contains(&module.index) {
        return None;
    }

    // Pattern C: Canonical ABI memory / realloc holder shim (e.g. `$mem_holder`, `$canon_mem`).
    let exports_only_canon_support = !module.exports.is_empty()
        && module.exports.iter().all(|e| {
            (e.kind == EntityKind::Memory && e.name == "memory")
                || (e.kind == EntityKind::Func
                    && matches!(
                        e.name.as_str(),
                        "cabi_realloc" | "cabi_export_realloc" | "cabi_import_realloc"
                    ))
                || (e.kind == EntityKind::Table && e.name == "__indirect_function_table")
        });
    if module.imports.is_empty() && exports_only_canon_support && !has_language_producer(module) {
        if canonical_mem_holders.contains(&module.index) {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Deterministic,
                signal: "canonical-memory-holder".to_string(),
                detail: "supplies memory/cabi_realloc solely for Canonical ABI options".to_string(),
            });
        } else {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Heuristic,
                signal: "memory-realloc-only-module".to_string(),
                detail: "zero-import module exporting only memory and cabi_realloc".to_string(),
            });
        }
        return Some(ModuleRoleInfo {
            role: ModuleRole::Shim,
            adapter_subtype: None,
            evidence,
        });
    }

    // Pattern D (Heuristic): Tiny forwarding-only composition shim (e.g. `$shim` in case 09).
    // Must not have a language producer, memory, globals, or lifted exports; only imports
    // functions and exports functions wired internally to another Core module, AND must have
    // a concrete shim bridge signal (lowered import, wit-component producer, or shim name)
    // so pure-math internal user modules are not misclassified.
    let only_func_imports =
        !module.imports.is_empty() && module.imports.iter().all(|i| i.kind == EntityKind::Func);
    let only_func_exports =
        !module.exports.is_empty() && module.exports.iter().all(|e| e.kind == EntityKind::Func);
    let minimal_structure = module.memories.is_empty()
        && module.globals.is_empty()
        && module.defined_function_count <= (module.exports.len() as u32).saturating_add(2);

    let incoming_lowered = node.wiring.edges.iter().any(|e| {
        e.target_module_index == module.index
            && matches!(
                &e.source,
                WiringSource::CanonicalOp { .. } | WiringSource::ComponentImport { .. }
            )
    });
    let has_wit_comp_producer = has_wit_component_only_producer(module);
    let has_shim_name = module.name.as_deref().is_some_and(|n| {
        let lower = n.to_ascii_lowercase();
        lower.contains("shim") || lower.contains("trampoline") || lower.contains("fixup")
    });

    if !has_language_producer(module)
        && only_func_imports
        && only_func_exports
        && minimal_structure
        && internal_providers.contains(&module.index)
        && (incoming_lowered || has_wit_comp_producer || has_shim_name)
    {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Heuristic,
            signal: "forwarding-only-shim".to_string(),
            detail: format!(
                "minimal stateless module ({} import(s), {} func export(s)) forwarding internally to another Core module",
                module.imports.len(),
                module.exports.len()
            ),
        });
        if has_wit_comp_producer {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Deterministic,
                signal: "wit-component-generated".to_string(),
                detail: "producers section lists wit-component without a source language"
                    .to_string(),
            });
        }
        if incoming_lowered {
            evidence.push(RoleEvidence {
                confidence: EvidenceConfidence::Deterministic,
                signal: "bridges-lowered-import".to_string(),
                detail: "forwards lowered Component import into downstream Core module".to_string(),
            });
        }
        return Some(ModuleRoleInfo {
            role: ModuleRole::Shim,
            adapter_subtype: None,
            evidence,
        });
    }

    None
}

fn classify_as_user(module: &CoreModuleInfo, lifted_modules: &BTreeSet<u32>) -> ModuleRoleInfo {
    let mut evidence = Vec::new();

    if lifted_modules.contains(&module.index) {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "component-export-provider".to_string(),
            detail: "module exports are lifted to the Component boundary".to_string(),
        });
    }
    if has_entry_point_export(module) {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "entry-point-export".to_string(),
            detail: "exports `_start` or `_initialize` entry point".to_string(),
        });
    }
    if has_language_producer(module) {
        let langs: Vec<String> = module
            .producers
            .iter()
            .filter(|f| f.field == "language")
            .flat_map(|f| f.entries.iter().map(|e| e.name.clone()))
            .collect();
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Deterministic,
            signal: "language-producer".to_string(),
            detail: format!(
                "producers section declares language(s): {}",
                langs.join(", ")
            ),
        });
    }
    if module.imports.iter().any(|i| {
        matches!(
            i.module.as_str(),
            "wasi_snapshot_preview1" | "wasi_unstable"
        )
    }) {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Heuristic,
            signal: "wasi-p1-consumer".to_string(),
            detail: "imports WASI Preview 1 functions as an application consumer".to_string(),
        });
    }
    if evidence.is_empty() {
        evidence.push(RoleEvidence {
            confidence: EvidenceConfidence::Heuristic,
            signal: "default-user-role".to_string(),
            detail: "no adapter, shim, or resource-helper markers detected; defaulting to user"
                .to_string(),
        });
    }

    ModuleRoleInfo {
        role: ModuleRole::User,
        adapter_subtype: None,
        evidence,
    }
}

fn has_entry_point_export(module: &CoreModuleInfo) -> bool {
    module.exports.iter().any(|e| {
        e.kind == EntityKind::Func
            && matches!(
                e.name.as_str(),
                "_start" | "_initialize" | "wasi_thread_start"
            )
    })
}

fn has_language_producer(module: &CoreModuleInfo) -> bool {
    module
        .producers
        .iter()
        .any(|f| f.field == "language" && !f.entries.is_empty())
}

fn has_wit_component_only_producer(module: &CoreModuleInfo) -> bool {
    !has_language_producer(module)
        && module.producers.iter().any(|f| {
            f.entries
                .iter()
                .any(|e| e.name == "wit-component" || e.name.starts_with("wit-component:"))
        })
}

fn is_wasi_p1_syscall_name(name: &str) -> bool {
    matches!(
        name,
        "args_get"
            | "args_sizes_get"
            | "environ_get"
            | "environ_sizes_get"
            | "clock_res_get"
            | "clock_time_get"
            | "fd_advise"
            | "fd_allocate"
            | "fd_close"
            | "fd_datasync"
            | "fd_fdstat_get"
            | "fd_fdstat_set_flags"
            | "fd_fdstat_set_rights"
            | "fd_filestat_get"
            | "fd_filestat_set_size"
            | "fd_filestat_set_times"
            | "fd_pread"
            | "fd_prestat_get"
            | "fd_prestat_dir_name"
            | "fd_pwrite"
            | "fd_read"
            | "fd_readdir"
            | "fd_renumber"
            | "fd_seek"
            | "fd_sync"
            | "fd_tell"
            | "fd_write"
            | "path_create_directory"
            | "path_filestat_get"
            | "path_filestat_set_times"
            | "path_link"
            | "path_open"
            | "path_readlink"
            | "path_remove_directory"
            | "path_rename"
            | "path_symlink"
            | "path_unlink_file"
            | "poll_oneoff"
            | "proc_exit"
            | "proc_raise"
            | "sched_yield"
            | "random_get"
            | "sock_accept"
            | "sock_recv"
            | "sock_send"
            | "sock_shutdown"
    )
}

#[derive(Debug, Clone)]
struct TraceStep {
    module_index: u32,
    requested_export: Option<String>,
    via_modules: Vec<String>,
    via_roles: Vec<ModuleRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RelationKey {
    user_module_index: u32,
    direction: WitDirection,
    interface_id: String,
    item_name: Option<String>,
    via_modules: Vec<String>,
    source_core_import: Option<String>,
}

/// Derives logical user-module-to-WIT relations across adapter, shim, and resource-helper layers.
fn trace_logical_wit_relations(
    node: &ComponentNode,
    fixup_targets: &BTreeMap<u32, BTreeSet<u32>>,
) -> Vec<LogicalWitRelation> {
    let module_by_index: BTreeMap<u32, &CoreModuleInfo> =
        node.core_modules.iter().map(|m| (m.index, m)).collect();

    let role_of = |idx: u32| -> ModuleRole {
        module_by_index
            .get(&idx)
            .and_then(|m| m.role.as_ref())
            .map_or(ModuleRole::User, |r| r.role)
    };

    // Index incoming wiring edges by target module index.
    let mut incoming_by_target: BTreeMap<u32, Vec<&WiringEdge>> = BTreeMap::new();
    for edge in &node.wiring.edges {
        incoming_by_target
            .entry(edge.target_module_index)
            .or_default()
            .push(edge);
    }

    let mut seen: BTreeSet<RelationKey> = BTreeSet::new();
    let mut relations = Vec::new();

    let mut record = |rel: LogicalWitRelation| {
        let key = RelationKey {
            user_module_index: rel.user_module_index,
            direction: rel.direction,
            interface_id: rel.interface_id.clone(),
            item_name: rel.item_name.clone(),
            via_modules: rel.via_modules.clone(),
            source_core_import: rel.source_core_import.clone(),
        };
        if seen.insert(key) {
            relations.push(rel);
        }
    };

    // 1. Import-side tracing: from each `User` module, walk upstream through non-`User`
    //    intermediate modules (`Adapter`, `Shim`, `ResourceHelper`) to underlying WIT imports.
    for user_mod in &node.core_modules {
        if role_of(user_mod.index) != ModuleRole::User {
            continue;
        }
        let Some(user_edges) = incoming_by_target.get(&user_mod.index) else {
            continue;
        };

        for edge in user_edges {
            let WiringSource::CoreModuleExport {
                module_index: first_mid,
                module_path: first_mid_path,
                export_name: first_export,
                ..
            } = &edge.source
            else {
                continue;
            };

            let first_role = role_of(*first_mid);
            if first_role == ModuleRole::User {
                continue;
            }

            let source_core_import = Some(match &edge.import_name {
                Some(name) => format!("{}::{name}", edge.import_module),
                None => edge.import_module.clone(),
            });

            let mut queue = VecDeque::new();
            let mut visited = BTreeSet::new();
            visited.insert(user_mod.index);
            visited.insert(*first_mid);

            queue.push_back(TraceStep {
                module_index: *first_mid,
                requested_export: Some(first_export.clone()),
                via_modules: vec![first_mid_path.clone()],
                via_roles: vec![first_role],
            });

            while let Some(step) = queue.pop_front() {
                let mut found_edge_wit = false;
                let mut walked_upstream = false;
                let mut has_unresolved_direct_edge = false;

                // 1a. Check incoming wiring edges of the intermediate module.
                if let Some(mid_edges) = incoming_by_target.get(&step.module_index) {
                    for mid_edge in mid_edges {
                        match &mid_edge.source {
                            WiringSource::CanonicalOp {
                                target_interface: Some(iface),
                                target_item,
                                ..
                            } => {
                                found_edge_wit = true;
                                record(LogicalWitRelation {
                                    user_module_path: user_mod.path.clone(),
                                    user_module_index: user_mod.index,
                                    direction: WitDirection::Import,
                                    interface_id: iface.clone(),
                                    item_name: target_item.clone(),
                                    via_modules: step.via_modules.clone(),
                                    via_roles: step.via_roles.clone(),
                                    source_core_import: source_core_import.clone(),
                                });
                            }
                            WiringSource::ComponentImport {
                                import_name,
                                item_name,
                            } => {
                                found_edge_wit = true;
                                record(LogicalWitRelation {
                                    user_module_path: user_mod.path.clone(),
                                    user_module_index: user_mod.index,
                                    direction: WitDirection::Import,
                                    interface_id: import_name.clone(),
                                    item_name: item_name.clone(),
                                    via_modules: step.via_modules.clone(),
                                    via_roles: step.via_roles.clone(),
                                    source_core_import: source_core_import.clone(),
                                });
                            }
                            WiringSource::ComponentInstanceExport { export_name, .. } => {
                                found_edge_wit = true;
                                record(LogicalWitRelation {
                                    user_module_path: user_mod.path.clone(),
                                    user_module_index: user_mod.index,
                                    direction: WitDirection::Import,
                                    interface_id: export_name.clone(),
                                    item_name: mid_edge.import_name.clone(),
                                    via_modules: step.via_modules.clone(),
                                    via_roles: step.via_roles.clone(),
                                    source_core_import: source_core_import.clone(),
                                });
                            }
                            WiringSource::CoreModuleExport {
                                module_index: next_idx,
                                module_path: next_path,
                                export_name: next_export,
                                ..
                            } => {
                                let next_role = role_of(*next_idx);
                                if next_role != ModuleRole::User {
                                    walked_upstream = true;
                                    if visited.insert(*next_idx) {
                                        let mut next_via_mods = step.via_modules.clone();
                                        next_via_mods.push(next_path.clone());
                                        let mut next_via_roles = step.via_roles.clone();
                                        next_via_roles.push(next_role);
                                        queue.push_back(TraceStep {
                                            module_index: *next_idx,
                                            requested_export: Some(next_export.clone()),
                                            via_modules: next_via_mods,
                                            via_roles: next_via_roles,
                                        });
                                    }
                                }
                            }
                            WiringSource::CanonicalOp {
                                target_interface: None,
                                ..
                            } => {
                                has_unresolved_direct_edge = true;
                            }
                            WiringSource::SyntheticInstance { .. }
                            | WiringSource::Unknown { .. } => {}
                        }
                    }
                }

                // 1b. Handle `wit-component` table-fixup pattern: trampoline shim exports numeric
                //     slot `"k"` and `$imports` table; companion fixup shim imports `"actual"::"k"`
                //     from a lowered WIT function. Skip non-slot helper exports (e.g. `$get-tls-base`).
                if let Some(slot) = step.requested_export.as_deref()
                    && !slot.is_empty()
                    && slot.chars().all(|c| c.is_ascii_digit())
                    && let Some(fixup_indices) = fixup_targets.get(&step.module_index)
                {
                    for &fixup_idx in fixup_indices {
                        let fixup_role = role_of(fixup_idx);
                        if fixup_role == ModuleRole::User {
                            continue;
                        }
                        let Some(fixup_edges) = incoming_by_target.get(&fixup_idx) else {
                            continue;
                        };
                        let fixup_path = module_by_index
                            .get(&fixup_idx)
                            .map(|m| m.path.clone())
                            .unwrap_or_else(|| format!("module[{fixup_idx}]"));

                        for f_edge in fixup_edges {
                            if f_edge.import_name.as_deref() != Some(slot) {
                                continue;
                            }
                            match &f_edge.source {
                                WiringSource::CanonicalOp {
                                    target_interface: Some(iface),
                                    target_item,
                                    ..
                                } => {
                                    found_edge_wit = true;
                                    let mut via_mods = step.via_modules.clone();
                                    via_mods.push(fixup_path.clone());
                                    let mut via_roles = step.via_roles.clone();
                                    via_roles.push(fixup_role);
                                    record(LogicalWitRelation {
                                        user_module_path: user_mod.path.clone(),
                                        user_module_index: user_mod.index,
                                        direction: WitDirection::Import,
                                        interface_id: iface.clone(),
                                        item_name: target_item.clone(),
                                        via_modules: via_mods,
                                        via_roles,
                                        source_core_import: source_core_import.clone(),
                                    });
                                }
                                WiringSource::ComponentImport {
                                    import_name,
                                    item_name,
                                } => {
                                    found_edge_wit = true;
                                    let mut via_mods = step.via_modules.clone();
                                    via_mods.push(fixup_path.clone());
                                    let mut via_roles = step.via_roles.clone();
                                    via_roles.push(fixup_role);
                                    record(LogicalWitRelation {
                                        user_module_path: user_mod.path.clone(),
                                        user_module_index: user_mod.index,
                                        direction: WitDirection::Import,
                                        interface_id: import_name.clone(),
                                        item_name: item_name.clone(),
                                        via_modules: via_mods,
                                        via_roles,
                                        source_core_import: source_core_import.clone(),
                                    });
                                }
                                _ => {}
                            }
                        }
                    }
                }

                // 1c. Fallback to explicit `node.wit_mappings` / `module.wit_interfaces` on this
                //     intermediate module when wiring edges did not directly carry `target_interface`.
                if !found_edge_wit && (has_unresolved_direct_edge || !walked_upstream) {
                    for mapping in &node.wit_mappings {
                        if mapping.module_index == step.module_index
                            && mapping.direction == WitDirection::Import
                        {
                            record(LogicalWitRelation {
                                user_module_path: user_mod.path.clone(),
                                user_module_index: user_mod.index,
                                direction: WitDirection::Import,
                                interface_id: mapping.interface.raw.clone(),
                                item_name: mapping.item_name.clone(),
                                via_modules: step.via_modules.clone(),
                                via_roles: step.via_roles.clone(),
                                source_core_import: source_core_import.clone(),
                            });
                        }
                    }
                    if let Some(mid_mod) = module_by_index.get(&step.module_index) {
                        for wit_iface in &mid_mod.wit_interfaces {
                            if wit_iface.direction != WitDirection::Import {
                                continue;
                            }
                            if wit_iface.items.is_empty() {
                                record(LogicalWitRelation {
                                    user_module_path: user_mod.path.clone(),
                                    user_module_index: user_mod.index,
                                    direction: WitDirection::Import,
                                    interface_id: wit_iface.id.raw.clone(),
                                    item_name: None,
                                    via_modules: step.via_modules.clone(),
                                    via_roles: step.via_roles.clone(),
                                    source_core_import: source_core_import.clone(),
                                });
                            } else {
                                for item in &wit_iface.items {
                                    record(LogicalWitRelation {
                                        user_module_path: user_mod.path.clone(),
                                        user_module_index: user_mod.index,
                                        direction: WitDirection::Import,
                                        interface_id: wit_iface.id.raw.clone(),
                                        item_name: Some(item.clone()),
                                        via_modules: step.via_modules.clone(),
                                        via_roles: step.via_roles.clone(),
                                        source_core_import: source_core_import.clone(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Export-side tracing: when an `Adapter` or `Shim` imports a `User` module's export
    //    (e.g. a WASI P1 command adapter calling `$user_app::_start`) and lifts a WIT export
    //    (e.g. `wasi:cli/run@0.2.0`), record the logical export relation for the user module.
    for mid_mod in &node.core_modules {
        let mid_role = role_of(mid_mod.index);
        if mid_role == ModuleRole::User {
            continue;
        }
        let Some(mid_edges) = incoming_by_target.get(&mid_mod.index) else {
            continue;
        };

        let mid_wit_exports: Vec<(String, Option<String>)> = node
            .wit_mappings
            .iter()
            .filter(|m| m.module_index == mid_mod.index && m.direction == WitDirection::Export)
            .map(|m| (m.interface.raw.clone(), m.item_name.clone()))
            .chain(
                mid_mod
                    .wit_interfaces
                    .iter()
                    .filter(|w| w.direction == WitDirection::Export)
                    .flat_map(|w| {
                        if w.items.is_empty() {
                            vec![(w.id.raw.clone(), None)]
                        } else {
                            w.items
                                .iter()
                                .map(|i| (w.id.raw.clone(), Some(i.clone())))
                                .collect()
                        }
                    }),
            )
            .collect();

        if mid_wit_exports.is_empty() {
            continue;
        }

        // Group incoming user-module exports by `(user_idx, user_path)` so we can prefer the
        // exact matching core export (e.g. `wasi:cli/run@0.3.0#run`) over support symbols such as
        // `cabi_realloc` or `__wasm_task_hook` when both are wired into the same shim/adapter.
        let mut user_exports_by_mod: BTreeMap<(u32, String), BTreeSet<String>> = BTreeMap::new();
        for edge in mid_edges {
            if let WiringSource::CoreModuleExport {
                module_index: user_idx,
                module_path: user_path,
                export_name,
                ..
            } = &edge.source
                && role_of(*user_idx) == ModuleRole::User
            {
                user_exports_by_mod
                    .entry((*user_idx, user_path.clone()))
                    .or_default()
                    .insert(export_name.clone());
            }
        }

        for ((user_idx, user_path), export_names) in user_exports_by_mod {
            let non_support: Vec<&String> = export_names
                .iter()
                .filter(|name| {
                    !matches!(
                        name.as_str(),
                        "memory"
                            | "cabi_realloc"
                            | "cabi_export_realloc"
                            | "cabi_import_realloc"
                            | "__wasm_task_hook"
                    )
                })
                .collect();
            let candidates: Vec<&String> = if non_support.is_empty() {
                export_names.iter().collect()
            } else {
                non_support
            };

            for (iface_id, item_name) in &mid_wit_exports {
                let exact_matches: Vec<&String> = candidates
                    .iter()
                    .copied()
                    .filter(|exp| {
                        exp.contains(iface_id.as_str())
                            || item_name
                                .as_deref()
                                .is_some_and(|item| exp.ends_with(&format!("#{item}")))
                    })
                    .collect();
                let chosen = if exact_matches.is_empty() {
                    &candidates
                } else {
                    &exact_matches
                };
                for export_name in chosen {
                    record(LogicalWitRelation {
                        user_module_path: user_path.clone(),
                        user_module_index: user_idx,
                        direction: WitDirection::Export,
                        interface_id: iface_id.clone(),
                        item_name: item_name.clone(),
                        via_modules: vec![mid_mod.path.clone()],
                        via_roles: vec![mid_role],
                        source_core_import: Some((*export_name).clone()),
                    });
                }
            }
        }
    }

    relations.sort_by(|a, b| {
        (
            a.user_module_index,
            a.direction,
            &a.interface_id,
            &a.item_name,
            &a.via_modules,
            &a.source_core_import,
        )
            .cmp(&(
                b.user_module_index,
                b.direction,
                &b.interface_id,
                &b.item_name,
                &b.via_modules,
                &b.source_core_import,
            ))
    });

    relations
}

/// Propagates logically traced WIT interfaces onto each user module's `wit_interfaces` list
/// (without duplicating interfaces already directly attached) so filters such as `--interface`
/// match user modules even when adapters/shims are hidden.
fn attach_logical_wit_to_user_modules(node: &mut ComponentNode, relations: &[LogicalWitRelation]) {
    let scope_by_iface: BTreeMap<String, BoundaryScope> = node
        .wit_interfaces
        .iter()
        .map(|w| (w.id.raw.clone(), w.scope))
        .collect();

    for rel in relations {
        let Some(user_mod) = node
            .core_modules
            .iter_mut()
            .find(|m| m.index == rel.user_module_index)
        else {
            continue;
        };

        let scope = scope_by_iface
            .get(&rel.interface_id)
            .copied()
            .unwrap_or(BoundaryScope::Host);

        let via_label = if rel.via_roles.contains(&ModuleRole::Adapter) {
            "logical-via-adapter"
        } else if rel.via_roles.contains(&ModuleRole::Shim) {
            "logical-via-shim"
        } else {
            "logical-via-helper"
        };

        if let Some(existing) = user_mod
            .wit_interfaces
            .iter_mut()
            .find(|w| w.id.raw == rel.interface_id && w.direction == rel.direction)
        {
            if let Some(item) = &rel.item_name
                && !existing.items.contains(item)
            {
                existing.items.push(item.clone());
                existing.items.sort();
            }
        } else {
            user_mod.wit_interfaces.push(ModuleWitInterface {
                id: WitInterfaceId::parse(&rel.interface_id),
                direction: rel.direction,
                scope,
                items: rel.item_name.iter().cloned().collect(),
                via_canonical_op: Some(via_label.to_string()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        CanonicalOpInfo, CanonicalOptions, CoreEntityRef, CoreExport, CoreImport, CoreModuleInfo,
        EntitySignature, FuncSignature, MemorySignature, ProducerEntry, ProducersField,
        TableSignature, WiringEdge, WiringGraph, WitInterfaceInfo, WitModuleMapping,
    };

    fn func_sig() -> EntitySignature {
        EntitySignature::Func(FuncSignature {
            type_index: 0,
            params: vec![],
            results: vec![],
        })
    }

    fn mem_sig() -> EntitySignature {
        EntitySignature::Memory(MemorySignature {
            initial: 1,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        })
    }

    fn table_sig() -> EntitySignature {
        EntitySignature::Table(TableSignature {
            element_type: "funcref".to_string(),
            initial: 2,
            maximum: Some(2),
            table64: false,
            shared: false,
        })
    }

    fn make_import(module: &str, name: &str, kind: EntityKind) -> CoreImport {
        let signature = match kind {
            EntityKind::Memory => mem_sig(),
            EntityKind::Table => table_sig(),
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
        let signature = match kind {
            EntityKind::Memory => mem_sig(),
            EntityKind::Table => table_sig(),
            _ => func_sig(),
        };
        CoreExport {
            name: name.to_string(),
            kind,
            index: 0,
            signature: Some(signature),
        }
    }

    #[test]
    fn classifies_p1_adapter_shim_user_and_traces_logical_wit() {
        // Mirrors fixture `09-component-p1-adapter`:
        // module[0]: $shim (forwards env::stdout_write -> fwd)
        // module[1]: $p1_adapter (wit-component:adapter, exports fd_write, cabi_realloc, memory)
        // module[2]: $user_app (imports wasi_snapshot_preview1::fd_write, exports _start, memory)
        // module[3]: $canon_mem (exports memory, cabi_realloc)
        let shim_mod = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            name: Some("shim".to_string()),
            defined_function_count: 1,
            imports: vec![make_import("env", "stdout_write", EntityKind::Func)],
            exports: vec![make_export("fwd", EntityKind::Func)],
            ..Default::default()
        };

        let adapter_mod = CoreModuleInfo {
            path: "module[1]".to_string(),
            index: 1,
            name: Some("p1_adapter".to_string()),
            defined_function_count: 2,
            memories: vec![MemorySignature {
                initial: 1,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            }],
            imports: vec![make_import("env", "stdout_write", EntityKind::Func)],
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("cabi_realloc", EntityKind::Func),
                make_export("fd_write", EntityKind::Func),
            ],
            producers: vec![ProducersField {
                field: "processed-by".to_string(),
                entries: vec![ProducerEntry {
                    name: "wit-component:adapter".to_string(),
                    version: "0.1.0".to_string(),
                }],
            }],
            ..Default::default()
        };

        let user_mod = CoreModuleInfo {
            path: "module[2]".to_string(),
            index: 2,
            name: Some("user_app".to_string()),
            defined_function_count: 1,
            memories: vec![MemorySignature {
                initial: 1,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            }],
            imports: vec![make_import(
                "wasi_snapshot_preview1",
                "fd_write",
                EntityKind::Func,
            )],
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("_start", EntityKind::Func),
            ],
            ..Default::default()
        };

        let canon_mem = CoreModuleInfo {
            path: "module[3]".to_string(),
            index: 3,
            name: Some("canon_mem".to_string()),
            defined_function_count: 1,
            memories: vec![MemorySignature {
                initial: 1,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            }],
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("cabi_realloc", EntityKind::Func),
            ],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![shim_mod, adapter_mod, user_mod, canon_mem],
            canonical_ops: vec![
                CanonicalOpInfo {
                    index: 0,
                    op: "lower".to_string(),
                    is_async: false,
                    options: CanonicalOptions {
                        memory: Some(CoreEntityRef {
                            module_index: Some(3),
                            module_path: Some("module[3]".to_string()),
                            instance_id: Some("core-instance[0]".to_string()),
                            entity_index: 0,
                            export_name: Some("memory".to_string()),
                        }),
                        realloc: Some(CoreEntityRef {
                            module_index: Some(3),
                            module_path: Some("module[3]".to_string()),
                            instance_id: Some("core-instance[0]".to_string()),
                            entity_index: 0,
                            export_name: Some("cabi_realloc".to_string()),
                        }),
                        ..Default::default()
                    },
                    core_func: None,
                    component_func_index: Some(0),
                    resource_type_index: None,
                    type_index: None,
                    associated_modules: vec!["module[3]".to_string()],
                },
                CanonicalOpInfo {
                    index: 1,
                    op: "lift".to_string(),
                    is_async: false,
                    options: CanonicalOptions::default(),
                    core_func: Some(CoreEntityRef {
                        module_index: Some(2),
                        module_path: Some("module[2]".to_string()),
                        instance_id: Some("core-instance[3]".to_string()),
                        entity_index: 0,
                        export_name: Some("_start".to_string()),
                    }),
                    component_func_index: None,
                    resource_type_index: None,
                    type_index: None,
                    associated_modules: vec!["module[2]".to_string()],
                },
            ],
            wit_interfaces: vec![WitInterfaceInfo {
                id: WitInterfaceId::parse("wasi:cli/stdout@0.2.0"),
                direction: WitDirection::Import,
                scope: BoundaryScope::Host,
                items: vec![],
            }],
            wiring: WiringGraph {
                edges: vec![
                    WiringEdge {
                        id: "edge[0]".to_string(),
                        target_instance_id: "core-instance[1]".to_string(),
                        target_module_index: 0,
                        target_module_path: "module[0]".to_string(),
                        import_module: "env".to_string(),
                        import_name: Some("stdout_write".to_string()),
                        source: WiringSource::CanonicalOp {
                            canonical_index: 0,
                            op_name: "lower".to_string(),
                            target_interface: Some("wasi:cli/stdout@0.2.0".to_string()),
                            target_item: Some("write-via-stream".to_string()),
                        },
                    },
                    WiringEdge {
                        id: "edge[1]".to_string(),
                        target_instance_id: "core-instance[2]".to_string(),
                        target_module_index: 1,
                        target_module_path: "module[1]".to_string(),
                        import_module: "env".to_string(),
                        import_name: Some("stdout_write".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "core-instance[1]".to_string(),
                            module_index: 0,
                            module_path: "module[0]".to_string(),
                            export_name: "fwd".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "edge[2]".to_string(),
                        target_instance_id: "core-instance[3]".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "wasi_snapshot_preview1".to_string(),
                        import_name: Some("fd_write".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "core-instance[2]".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "fd_write".to_string(),
                        },
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        };

        classify_component_roles(&mut root);

        assert_eq!(
            root.core_modules[0].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );
        let adapter_role = root.core_modules[1].role.as_ref().unwrap();
        assert_eq!(adapter_role.role, ModuleRole::Adapter);
        assert_eq!(adapter_role.adapter_subtype, Some(AdapterSubtype::Command));
        assert!(
            adapter_role
                .evidence
                .iter()
                .any(|e| e.confidence == EvidenceConfidence::Deterministic)
        );

        assert_eq!(
            root.core_modules[2].role.as_ref().unwrap().role,
            ModuleRole::User
        );
        assert_eq!(
            root.core_modules[3].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );

        // Verify logical WIT relation traced from user_app -> p1_adapter -> shim -> wasi:cli/stdout@0.2.0
        assert_eq!(root.logical_wit_relations.len(), 1);
        let rel = &root.logical_wit_relations[0];
        assert_eq!(rel.user_module_path, "module[2]");
        assert_eq!(rel.interface_id, "wasi:cli/stdout@0.2.0");
        assert_eq!(rel.item_name.as_deref(), Some("write-via-stream"));
        assert_eq!(rel.via_modules, vec!["module[1]", "module[0]"]);
        assert_eq!(rel.via_roles, vec![ModuleRole::Adapter, ModuleRole::Shim]);
        assert_eq!(
            rel.source_core_import.as_deref(),
            Some("wasi_snapshot_preview1::fd_write")
        );

        // Also propagated to user module's wit_interfaces.
        assert!(
            root.core_modules[2]
                .wit_interfaces
                .iter()
                .any(|w| w.id.raw == "wasi:cli/stdout@0.2.0")
        );
    }

    #[test]
    fn wit_component_trampoline_and_fixup_shims_trace_table_slots() {
        let user_mod = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            defined_function_count: 100,
            imports: vec![make_import("wasi:io/poll@0.2.12", "poll", EntityKind::Func)],
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("wasi:cli/run@0.2.12#run", EntityKind::Func),
            ],
            producers: vec![ProducersField {
                field: "language".to_string(),
                entries: vec![ProducerEntry {
                    name: "Rust".to_string(),
                    version: "".to_string(),
                }],
            }],
            ..Default::default()
        };

        let trampoline = CoreModuleInfo {
            path: "module[1]".to_string(),
            index: 1,
            defined_function_count: 1,
            exports: vec![
                make_export("0", EntityKind::Func),
                make_export("$imports", EntityKind::Table),
            ],
            ..Default::default()
        };

        let fixup = CoreModuleInfo {
            path: "module[2]".to_string(),
            index: 2,
            defined_function_count: 0,
            imports: vec![
                make_import("actual", "0", EntityKind::Func),
                make_import("shim", "$imports", EntityKind::Table),
            ],
            exports: vec![],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![user_mod, trampoline, fixup],
            wiring: WiringGraph {
                edges: vec![
                    WiringEdge {
                        id: "e0".to_string(),
                        target_instance_id: "ci0".to_string(),
                        target_module_index: 0,
                        target_module_path: "module[0]".to_string(),
                        import_module: "wasi:io/poll@0.2.12".to_string(),
                        import_name: Some("poll".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci1".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "0".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e1".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "shim".to_string(),
                        import_name: Some("$imports".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci1".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "$imports".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e2".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "actual".to_string(),
                        import_name: Some("0".to_string()),
                        source: WiringSource::CanonicalOp {
                            canonical_index: 0,
                            op_name: "lower".to_string(),
                            target_interface: Some("wasi:io/poll@0.2.12".to_string()),
                            target_item: Some("poll".to_string()),
                        },
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        };

        classify_component_roles(&mut root);

        assert_eq!(
            root.core_modules[0].role.as_ref().unwrap().role,
            ModuleRole::User
        );
        assert_eq!(
            root.core_modules[1].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );
        assert_eq!(
            root.core_modules[2].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );

        assert_eq!(root.logical_wit_relations.len(), 1);
        let rel = &root.logical_wit_relations[0];
        assert_eq!(rel.user_module_index, 0);
        assert_eq!(rel.interface_id, "wasi:io/poll@0.2.12");
        assert_eq!(rel.item_name.as_deref(), Some("poll"));
        assert_eq!(rel.via_modules, vec!["module[1]", "module[2]"]);
        assert_eq!(rel.via_roles, vec![ModuleRole::Shim, ModuleRole::Shim]);
    }

    #[test]
    fn small_user_modules_are_never_misclassified_as_shims() {
        // Mirrors `12-component-wac-composed` ($math and $app) and `08-component-nested-multi-inst`.
        let small_app = CoreModuleInfo {
            path: "component[1]/module[0]".to_string(),
            index: 0,
            defined_function_count: 1,
            imports: vec![make_import("acme:math/ops@0.1.0", "add", EntityKind::Func)],
            exports: vec![make_export("run", EntityKind::Func)],
            ..Default::default()
        };

        let mut nested = ComponentNode {
            path: "component[1]".to_string(),
            core_modules: vec![small_app],
            canonical_ops: vec![CanonicalOpInfo {
                index: 1,
                op: "lift".to_string(),
                is_async: false,
                options: CanonicalOptions::default(),
                core_func: Some(CoreEntityRef {
                    module_index: Some(0),
                    module_path: Some("component[1]/module[0]".to_string()),
                    instance_id: Some("ci0".to_string()),
                    entity_index: 0,
                    export_name: Some("run".to_string()),
                }),
                component_func_index: None,
                resource_type_index: None,
                type_index: None,
                associated_modules: vec!["component[1]/module[0]".to_string()],
            }],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            nested_components: vec![nested.clone()],
            ..Default::default()
        };

        classify_component_roles(&mut root);
        classify_component_roles(&mut nested);

        assert_eq!(
            root.nested_components[0].core_modules[0]
                .role
                .as_ref()
                .unwrap()
                .role,
            ModuleRole::User
        );
        assert_eq!(
            nested.core_modules[0].role.as_ref().unwrap().role,
            ModuleRole::User
        );
    }

    #[test]
    fn detects_adapter_subtypes_reactor_and_proxy() {
        // Reactor adapter
        let reactor_adapter = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            exports: vec![make_export("fd_write", EntityKind::Func)],
            producers: vec![ProducersField {
                field: "processed-by".to_string(),
                entries: vec![ProducerEntry {
                    name: "wit-component:adapter:reactor".to_string(),
                    version: "0.220.0".to_string(),
                }],
            }],
            ..Default::default()
        };

        // Proxy adapter inferred from wasi:http/incoming-handler
        let proxy_adapter = CoreModuleInfo {
            path: "module[1]".to_string(),
            index: 1,
            exports: vec![make_export("fd_write", EntityKind::Func)],
            producers: vec![ProducersField {
                field: "processed-by".to_string(),
                entries: vec![ProducerEntry {
                    name: "wit-component:adapter".to_string(),
                    version: "0.220.0".to_string(),
                }],
            }],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![reactor_adapter, proxy_adapter],
            wit_interfaces: vec![WitInterfaceInfo {
                id: WitInterfaceId::parse("wasi:http/incoming-handler@0.2.0"),
                direction: WitDirection::Export,
                scope: BoundaryScope::Host,
                items: vec![],
            }],
            ..Default::default()
        };

        classify_component_roles(&mut root);

        let r0 = root.core_modules[0].role.as_ref().unwrap();
        assert_eq!(r0.role, ModuleRole::Adapter);
        assert_eq!(r0.adapter_subtype, Some(AdapterSubtype::Reactor));

        let r1 = root.core_modules[1].role.as_ref().unwrap();
        assert_eq!(r1.role, ModuleRole::Adapter);
        assert_eq!(r1.adapter_subtype, Some(AdapterSubtype::Proxy));
    }

    #[test]
    fn detects_resource_helper_module() {
        let helper = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            imports: vec![make_import(
                "env",
                "[resource-drop]handle",
                EntityKind::Func,
            )],
            exports: vec![make_export("[resource-drop]handle", EntityKind::Func)],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![helper],
            wiring: WiringGraph {
                edges: vec![WiringEdge {
                    id: "e0".to_string(),
                    target_instance_id: "ci0".to_string(),
                    target_module_index: 0,
                    target_module_path: "module[0]".to_string(),
                    import_module: "env".to_string(),
                    import_name: Some("[resource-drop]handle".to_string()),
                    source: WiringSource::CanonicalOp {
                        canonical_index: 0,
                        op_name: "resource.drop".to_string(),
                        target_interface: None,
                        target_item: None,
                    },
                }],
                ..Default::default()
            },
            ..Default::default()
        };

        classify_component_roles(&mut root);

        let role = root.core_modules[0].role.as_ref().unwrap();
        assert_eq!(role.role, ModuleRole::ResourceHelper);
        assert!(
            role.evidence
                .iter()
                .any(|e| e.confidence == EvidenceConfidence::Deterministic)
        );
    }

    #[test]
    fn traces_export_side_adapter_relation() {
        let user_mod = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            exports: vec![make_export("_start", EntityKind::Func)],
            ..Default::default()
        };
        let adapter_mod = CoreModuleInfo {
            path: "module[1]".to_string(),
            index: 1,
            imports: vec![make_import("__main_module__", "_start", EntityKind::Func)],
            exports: vec![make_export("wasi:cli/run@0.2.0#run", EntityKind::Func)],
            producers: vec![ProducersField {
                field: "processed-by".to_string(),
                entries: vec![ProducerEntry {
                    name: "wit-component:adapter".to_string(),
                    version: "0.220.0".to_string(),
                }],
            }],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![user_mod, adapter_mod],
            wit_mappings: vec![WitModuleMapping {
                module_path: "module[1]".to_string(),
                module_index: 1,
                interface: WitInterfaceId::parse("wasi:cli/run@0.2.0"),
                direction: WitDirection::Export,
                scope: BoundaryScope::Host,
                item_name: Some("run".to_string()),
                core_symbol: Some("wasi:cli/run@0.2.0#run".to_string()),
                canonical_op_index: Some(0),
            }],
            wiring: WiringGraph {
                edges: vec![WiringEdge {
                    id: "e0".to_string(),
                    target_instance_id: "ci1".to_string(),
                    target_module_index: 1,
                    target_module_path: "module[1]".to_string(),
                    import_module: "__main_module__".to_string(),
                    import_name: Some("_start".to_string()),
                    source: WiringSource::CoreModuleExport {
                        instance_id: "ci0".to_string(),
                        module_index: 0,
                        module_path: "module[0]".to_string(),
                        export_name: "_start".to_string(),
                    },
                }],
                ..Default::default()
            },
            ..Default::default()
        };

        classify_component_roles(&mut root);

        assert_eq!(
            root.core_modules[0].role.as_ref().unwrap().role,
            ModuleRole::User
        );
        assert_eq!(
            root.core_modules[1].role.as_ref().unwrap().role,
            ModuleRole::Adapter
        );
        assert_eq!(root.logical_wit_relations.len(), 1);
        let rel = &root.logical_wit_relations[0];
        assert_eq!(rel.direction, WitDirection::Export);
        assert_eq!(rel.user_module_index, 0);
        assert_eq!(rel.interface_id, "wasi:cli/run@0.2.0");
        assert_eq!(rel.item_name.as_deref(), Some("run"));
        assert_eq!(rel.via_modules, vec!["module[1]"]);
    }

    #[test]
    fn cyclic_shim_edges_terminate_without_infinite_loop() {
        let shim_a = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            name: Some("shim_a".to_string()),
            defined_function_count: 1,
            imports: vec![make_import("env", "f", EntityKind::Func)],
            exports: vec![make_export("f", EntityKind::Func)],
            ..Default::default()
        };
        let shim_b = CoreModuleInfo {
            path: "module[1]".to_string(),
            index: 1,
            name: Some("shim_b".to_string()),
            defined_function_count: 1,
            imports: vec![make_import("env", "f", EntityKind::Func)],
            exports: vec![make_export("f", EntityKind::Func)],
            ..Default::default()
        };
        let user_mod = CoreModuleInfo {
            path: "module[2]".to_string(),
            index: 2,
            exports: vec![make_export("_start", EntityKind::Func)],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![shim_a, shim_b, user_mod],
            wiring: WiringGraph {
                edges: vec![
                    WiringEdge {
                        id: "e0".to_string(),
                        target_instance_id: "ci0".to_string(),
                        target_module_index: 0,
                        target_module_path: "module[0]".to_string(),
                        import_module: "env".to_string(),
                        import_name: Some("f".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci1".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "f".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e1".to_string(),
                        target_instance_id: "ci1".to_string(),
                        target_module_index: 1,
                        target_module_path: "module[1]".to_string(),
                        import_module: "env".to_string(),
                        import_name: Some("f".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci0".to_string(),
                            module_index: 0,
                            module_path: "module[0]".to_string(),
                            export_name: "f".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e2".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "env".to_string(),
                        import_name: Some("f".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci0".to_string(),
                            module_index: 0,
                            module_path: "module[0]".to_string(),
                            export_name: "f".to_string(),
                        },
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        };

        classify_component_roles(&mut root);

        assert_eq!(
            root.core_modules[0].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );
        assert_eq!(
            root.core_modules[1].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );
        assert_eq!(
            root.core_modules[2].role.as_ref().unwrap().role,
            ModuleRole::User
        );
        assert!(root.logical_wit_relations.is_empty());
    }

    #[test]
    fn internal_user_math_helper_without_shim_signals_stays_user() {
        let math_core = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            name: Some("math_core".to_string()),
            defined_function_count: 1,
            exports: vec![make_export("add", EntityKind::Func)],
            ..Default::default()
        };
        let math_wrapper = CoreModuleInfo {
            path: "module[1]".to_string(),
            index: 1,
            name: Some("math_wrapper".to_string()),
            defined_function_count: 1,
            imports: vec![make_import("math", "add", EntityKind::Func)],
            exports: vec![make_export("add_twice", EntityKind::Func)],
            ..Default::default()
        };
        let main_mod = CoreModuleInfo {
            path: "module[2]".to_string(),
            index: 2,
            defined_function_count: 1,
            imports: vec![make_import("wrapper", "add_twice", EntityKind::Func)],
            exports: vec![make_export("_start", EntityKind::Func)],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![math_core, math_wrapper, main_mod],
            wiring: WiringGraph {
                edges: vec![
                    WiringEdge {
                        id: "e0".to_string(),
                        target_instance_id: "ci1".to_string(),
                        target_module_index: 1,
                        target_module_path: "module[1]".to_string(),
                        import_module: "math".to_string(),
                        import_name: Some("add".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci0".to_string(),
                            module_index: 0,
                            module_path: "module[0]".to_string(),
                            export_name: "add".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e1".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "wrapper".to_string(),
                        import_name: Some("add_twice".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci1".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "add_twice".to_string(),
                        },
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        };

        classify_component_roles(&mut root);

        for m in &root.core_modules {
            assert_eq!(m.role.as_ref().unwrap().role, ModuleRole::User);
        }
    }

    #[test]
    fn wit_component_wasip3_tls_trampoline_and_task_hook_fixup_shims() {
        // Mirrors `11-component-rust-wasip3` generated by `wit-component 0.257.1`:
        // module[0]: Rust user module
        // module[1]: trampoline shim exporting `$imports`, `"0"`, `$get-tls-base`, `$set-tls-base`
        // module[2]: fixup/task-hook shim importing `shim::$imports`, `actual::0`, `main::{...}`,
        //            and exporting `hook0`/`hook1` with `canon lift` lifting `hook0`.
        let user_mod = CoreModuleInfo {
            path: "module[0]".to_string(),
            index: 0,
            defined_function_count: 100,
            imports: vec![
                make_import("env", "__wasm_get_tls_base", EntityKind::Func),
                make_import("wasi:cli/stdin@0.3.0", "read-via-stream", EntityKind::Func),
            ],
            exports: vec![
                make_export("memory", EntityKind::Memory),
                make_export("cabi_realloc", EntityKind::Func),
                make_export("__wasm_task_hook", EntityKind::Func),
                make_export("wasi:cli/run@0.3.0#run", EntityKind::Func),
            ],
            producers: vec![ProducersField {
                field: "language".to_string(),
                entries: vec![ProducerEntry {
                    name: "Rust".to_string(),
                    version: "".to_string(),
                }],
            }],
            ..Default::default()
        };

        let tls_trampoline = CoreModuleInfo {
            path: "module[1]".to_string(),
            index: 1,
            defined_function_count: 3,
            exports: vec![
                make_export("0", EntityKind::Func),
                make_export("$imports", EntityKind::Table),
                make_export("$get-tls-base", EntityKind::Func),
                make_export("$set-tls-base", EntityKind::Func),
            ],
            producers: vec![ProducersField {
                field: "processed-by".to_string(),
                entries: vec![ProducerEntry {
                    name: "wit-component".to_string(),
                    version: "0.257.1".to_string(),
                }],
            }],
            ..Default::default()
        };

        let task_hook_fixup = CoreModuleInfo {
            path: "module[2]".to_string(),
            index: 2,
            defined_function_count: 2,
            imports: vec![
                make_import("actual", "0", EntityKind::Func),
                make_import("main", "__wasm_task_hook", EntityKind::Func),
                make_import("main", "wasi:cli/run@0.3.0#run", EntityKind::Func),
                make_import("main", "cabi_realloc", EntityKind::Func),
                make_import("shim", "$imports", EntityKind::Table),
            ],
            exports: vec![
                make_export("hook0", EntityKind::Func),
                make_export("hook1", EntityKind::Func),
            ],
            producers: vec![ProducersField {
                field: "processed-by".to_string(),
                entries: vec![ProducerEntry {
                    name: "wit-component".to_string(),
                    version: "0.257.1".to_string(),
                }],
            }],
            ..Default::default()
        };

        let mut root = ComponentNode {
            path: "root".to_string(),
            core_modules: vec![user_mod, tls_trampoline, task_hook_fixup],
            canonical_ops: vec![CanonicalOpInfo {
                index: 10,
                op: "lift".to_string(),
                is_async: true,
                options: CanonicalOptions::default(),
                core_func: Some(CoreEntityRef {
                    module_index: Some(2),
                    module_path: Some("module[2]".to_string()),
                    instance_id: Some("ci2".to_string()),
                    entity_index: 0,
                    export_name: Some("hook0".to_string()),
                }),
                component_func_index: None,
                resource_type_index: None,
                type_index: None,
                associated_modules: vec!["module[2]".to_string()],
            }],
            wit_interfaces: vec![
                WitInterfaceInfo {
                    id: WitInterfaceId::parse("wasi:cli/stdin@0.3.0"),
                    direction: WitDirection::Import,
                    scope: BoundaryScope::Host,
                    items: vec![],
                },
                WitInterfaceInfo {
                    id: WitInterfaceId::parse("wasi:cli/run@0.3.0"),
                    direction: WitDirection::Export,
                    scope: BoundaryScope::Host,
                    items: vec![],
                },
            ],
            wit_mappings: vec![WitModuleMapping {
                module_path: "module[2]".to_string(),
                module_index: 2,
                interface: WitInterfaceId::parse("wasi:cli/run@0.3.0"),
                direction: WitDirection::Export,
                scope: BoundaryScope::Host,
                item_name: Some("run".to_string()),
                core_symbol: Some("hook0".to_string()),
                canonical_op_index: Some(10),
            }],
            wiring: WiringGraph {
                edges: vec![
                    WiringEdge {
                        id: "e_tls".to_string(),
                        target_instance_id: "ci0".to_string(),
                        target_module_index: 0,
                        target_module_path: "module[0]".to_string(),
                        import_module: "env".to_string(),
                        import_name: Some("__wasm_get_tls_base".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci1".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "$get-tls-base".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e0".to_string(),
                        target_instance_id: "ci0".to_string(),
                        target_module_index: 0,
                        target_module_path: "module[0]".to_string(),
                        import_module: "wasi:cli/stdin@0.3.0".to_string(),
                        import_name: Some("read-via-stream".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci1".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "0".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e1".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "shim".to_string(),
                        import_name: Some("$imports".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci1".to_string(),
                            module_index: 1,
                            module_path: "module[1]".to_string(),
                            export_name: "$imports".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e2".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "actual".to_string(),
                        import_name: Some("0".to_string()),
                        source: WiringSource::CanonicalOp {
                            canonical_index: 0,
                            op_name: "lower".to_string(),
                            target_interface: Some("wasi:cli/stdin@0.3.0".to_string()),
                            target_item: Some("read-via-stream".to_string()),
                        },
                    },
                    WiringEdge {
                        id: "e3".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "main".to_string(),
                        import_name: Some("__wasm_task_hook".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci0".to_string(),
                            module_index: 0,
                            module_path: "module[0]".to_string(),
                            export_name: "__wasm_task_hook".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e4".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "main".to_string(),
                        import_name: Some("cabi_realloc".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci0".to_string(),
                            module_index: 0,
                            module_path: "module[0]".to_string(),
                            export_name: "cabi_realloc".to_string(),
                        },
                    },
                    WiringEdge {
                        id: "e5".to_string(),
                        target_instance_id: "ci2".to_string(),
                        target_module_index: 2,
                        target_module_path: "module[2]".to_string(),
                        import_module: "main".to_string(),
                        import_name: Some("wasi:cli/run@0.3.0#run".to_string()),
                        source: WiringSource::CoreModuleExport {
                            instance_id: "ci0".to_string(),
                            module_index: 0,
                            module_path: "module[0]".to_string(),
                            export_name: "wasi:cli/run@0.3.0#run".to_string(),
                        },
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        };

        classify_component_roles(&mut root);

        assert_eq!(
            root.core_modules[0].role.as_ref().unwrap().role,
            ModuleRole::User
        );
        assert_eq!(
            root.core_modules[1].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );
        assert_eq!(
            root.core_modules[2].role.as_ref().unwrap().role,
            ModuleRole::Shim
        );

        // Both import-side (via trampoline + fixup) and export-side (via task-hook fixup)
        // logical WIT relations are traced back to module[0] cleanly without support-symbol noise.
        assert_eq!(root.logical_wit_relations.len(), 2);
        assert!(root.logical_wit_relations.iter().any(|r| {
            r.user_module_index == 0
                && r.direction == WitDirection::Import
                && r.interface_id == "wasi:cli/stdin@0.3.0"
                && r.via_modules == vec!["module[1]", "module[2]"]
        }));
        assert!(root.logical_wit_relations.iter().any(|r| {
            r.user_module_index == 0
                && r.direction == WitDirection::Export
                && r.interface_id == "wasi:cli/run@0.3.0"
                && r.via_modules == vec!["module[2]"]
                && r.source_core_import.as_deref() == Some("wasi:cli/run@0.3.0#run")
        }));
        assert!(
            root.core_modules[0]
                .wit_interfaces
                .iter()
                .any(|w| w.id.raw == "wasi:cli/run@0.3.0" && w.direction == WitDirection::Export)
        );
    }
}
