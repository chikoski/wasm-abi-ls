use std::collections::{BTreeMap, BTreeSet};

use crate::error::AbiError;
use crate::model::{
    BoundaryScope, ComponentItemKind, ComponentNode, ModuleWitInterface, WiringSource,
    WitDirection, WitInterfaceId, WitInterfaceInfo, WitItem, WitItemKind, WitModuleMapping,
};
use crate::wiring::{
    ComponentFuncOrigin, ComponentInstanceOrigin, ComponentScope, ParsedComponentType,
    ParsedDefinedType, ParsedFuncType, ParsedInstanceType, ParsedInstanceTypeEntry, ParsedTypeRef,
    ParsedValType, scan_component_scope,
};

const MAX_TYPE_DEPTH: usize = 32;

type ModuleWitAggKey = (u32, String, WitDirection, BoundaryScope);
type ModuleWitAggValue = (BTreeSet<String>, Option<String>);
type ModuleWitAgg = BTreeMap<ModuleWitAggKey, ModuleWitAggValue>;

/// Boundary-scope hints propagated top-down from parent Components to nested Components.
#[derive(Debug, Default)]
struct ScopeHints {
    is_root: bool,
    host_imports: BTreeSet<String>,
    host_exports: BTreeSet<String>,
    all_exports_host: bool,
}

impl ScopeHints {
    fn root() -> Self {
        Self {
            is_root: true,
            ..Default::default()
        }
    }

    fn import_scope(&self, name: &str) -> BoundaryScope {
        if self.is_root || self.host_imports.contains(name) {
            BoundaryScope::Host
        } else {
            BoundaryScope::Internal
        }
    }

    fn export_scope(&self, name: &str) -> BoundaryScope {
        if self.is_root || self.all_exports_host || self.host_exports.contains(name) {
            BoundaryScope::Host
        } else {
            BoundaryScope::Internal
        }
    }
}

/// Resolves Component WIT/WASI interfaces, boundary scopes (`host` vs `internal`),
/// and per-module WIT interface mappings (Issue #11).
///
/// `full_bytes` is the full input binary; each `ComponentNode`'s exact binary slice is
/// `&full_bytes[node.offset..node.offset + node.byte_size]`.
/// Populates `node.wit_interfaces`, `node.wit_mappings`, attaches per-module
/// `wit_interfaces` to `CoreModuleInfo`, and recurses into `node.nested_components`.
pub fn analyze_component(full_bytes: &[u8], node: &mut ComponentNode) -> Result<(), AbiError> {
    analyze_component_with_hints(full_bytes, node, &ScopeHints::root())
}

fn analyze_component_with_hints(
    full_bytes: &[u8],
    node: &mut ComponentNode,
    hints: &ScopeHints,
) -> Result<(), AbiError> {
    let scope = scan_component_scope(full_bytes, node)?;

    // Propagate Host vs Internal boundary hints down into nested components before recursing,
    // then analyze nested components so their resolved WIT items are available to parent exports.
    let child_hints_list = compute_child_hints(&scope, hints, node.nested_components.len());
    for (nested, child_hints) in node.nested_components.iter_mut().zip(&child_hints_list) {
        analyze_component_with_hints(full_bytes, nested, child_hints)?;
    }

    // 1. Collect Component-level WIT interfaces (imports + exports) with items & boundary scopes.
    let mut wit_interfaces = Vec::new();
    let mut import_scopes: BTreeMap<String, BoundaryScope> = BTreeMap::new();

    for imp in &scope.raw_imports {
        let boundary = hints.import_scope(&imp.name);
        import_scopes.insert(imp.name.clone(), boundary);

        let include = imp.kind == ComponentItemKind::Instance
            || (imp.kind == ComponentItemKind::Func && is_wit_qualified_name(&imp.name));
        if !include {
            continue;
        }

        let items = extract_import_items(&scope, &imp.name, &imp.ty_ref);
        wit_interfaces.push(WitInterfaceInfo {
            id: WitInterfaceId::parse(&imp.name),
            direction: WitDirection::Import,
            scope: boundary,
            items,
        });
    }

    for exp in &scope.raw_exports {
        let boundary = hints.export_scope(&exp.name);

        let include = exp.kind == ComponentItemKind::Instance
            || (exp.kind == ComponentItemKind::Func && is_wit_qualified_name(&exp.name));
        if !include {
            continue;
        }

        let items = extract_export_items(
            &scope,
            node,
            &exp.name,
            exp.kind,
            exp.item_index,
            exp.ty_ref.as_ref(),
        );
        wit_interfaces.push(WitInterfaceInfo {
            id: WitInterfaceId::parse(&exp.name),
            direction: WitDirection::Export,
            scope: boundary,
            items,
        });
    }

    // 2. Map Core modules in this scope to imported & exported WIT interfaces.
    let mut wit_mappings: Vec<WitModuleMapping> = Vec::new();
    // Per-module aggregated interfaces: (mod_idx, raw_iface, direction, scope) -> (items, via_op)
    let mut module_agg: ModuleWitAgg = BTreeMap::new();

    // 2a. Imported WIT interfaces traced via wiring edges -> CanonicalOp (lower / resource.*).
    for edge in &node.wiring.edges {
        let WiringSource::CanonicalOp {
            canonical_index,
            op_name,
            target_interface: Some(iface_name),
            target_item,
        } = &edge.source
        else {
            continue;
        };

        let Some(target_mod) = node.core_modules.get(edge.target_module_index as usize) else {
            continue;
        };
        if target_mod.path != edge.target_module_path {
            continue;
        }

        let boundary = import_scopes
            .get(iface_name)
            .copied()
            .unwrap_or_else(|| hints.import_scope(iface_name));

        let core_symbol = match &edge.import_name {
            Some(n) => format!("{}::{n}", edge.import_module),
            None => edge.import_module.clone(),
        };

        wit_mappings.push(WitModuleMapping {
            module_path: edge.target_module_path.clone(),
            module_index: edge.target_module_index,
            interface: WitInterfaceId::parse(iface_name),
            direction: WitDirection::Import,
            scope: boundary,
            item_name: target_item.clone(),
            core_symbol: Some(core_symbol),
            canonical_op_index: Some(*canonical_index),
        });

        let entry = module_agg
            .entry((
                edge.target_module_index,
                iface_name.clone(),
                WitDirection::Import,
                boundary,
            ))
            .or_insert_with(|| (BTreeSet::new(), Some(op_name.clone())));
        if let Some(item) = target_item {
            entry.0.insert(item.clone());
        }
        if entry.1.is_none() || op_name == "lower" {
            entry.1 = Some(op_name.clone());
        }
    }

    // 2b. Exported WIT interfaces traced via ComponentExport -> lifted CoreFunc.
    for exp in &scope.raw_exports {
        let boundary = hints.export_scope(&exp.name);
        match exp.kind {
            ComponentItemKind::Instance => {
                let inst_idx = scope.deref_component_instance(exp.item_index);
                match scope.component_instances.get(inst_idx as usize) {
                    Some(ComponentInstanceOrigin::FromExports { exports, .. }) => {
                        for se in exports {
                            if se.kind == ComponentItemKind::Func {
                                record_lifted_export_mapping(
                                    &scope,
                                    node,
                                    &exp.name,
                                    boundary,
                                    &se.name,
                                    se.index,
                                    &mut wit_mappings,
                                    &mut module_agg,
                                );
                            }
                        }
                    }
                    Some(ComponentInstanceOrigin::Instantiate { args, .. }) => {
                        for arg in args {
                            if arg.kind == ComponentItemKind::Func {
                                let item_name =
                                    arg.name.strip_prefix("import-func-").unwrap_or(&arg.name);
                                record_lifted_export_mapping(
                                    &scope,
                                    node,
                                    &exp.name,
                                    boundary,
                                    item_name,
                                    arg.index,
                                    &mut wit_mappings,
                                    &mut module_agg,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
            ComponentItemKind::Func if is_wit_qualified_name(&exp.name) => {
                record_lifted_export_mapping(
                    &scope,
                    node,
                    &exp.name,
                    boundary,
                    &exp.name,
                    exp.item_index,
                    &mut wit_mappings,
                    &mut module_agg,
                );
            }
            _ => {}
        }
    }

    // 3. Attach aggregated per-module `wit_interfaces` to each CoreModuleInfo.
    for module in &mut node.core_modules {
        module.wit_interfaces.clear();
    }
    for ((mod_idx, iface_raw, direction, boundary), (items, via_op)) in module_agg {
        if let Some(module) = node.core_modules.get_mut(mod_idx as usize) {
            module.wit_interfaces.push(ModuleWitInterface {
                id: WitInterfaceId::parse(&iface_raw),
                direction,
                scope: boundary,
                items: items.into_iter().collect(),
                via_canonical_op: via_op,
            });
        }
    }

    node.wit_interfaces = wit_interfaces;
    node.wit_mappings = wit_mappings;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_lifted_export_mapping(
    scope: &ComponentScope,
    node: &ComponentNode,
    interface_name: &str,
    boundary: BoundaryScope,
    item_name: &str,
    comp_func_index: u32,
    wit_mappings: &mut Vec<WitModuleMapping>,
    module_agg: &mut ModuleWitAgg,
) {
    let func_idx = scope.deref_component_func(comp_func_index);
    let Some(ComponentFuncOrigin::Lift {
        canonical_index,
        core_func_index,
        ..
    }) = scope.component_funcs.get(func_idx as usize)
    else {
        return;
    };

    let entity = scope.resolve_core_func(*core_func_index, node);
    let (Some(mod_idx), Some(mod_path)) = (entity.module_index, entity.module_path) else {
        return;
    };

    wit_mappings.push(WitModuleMapping {
        module_path: mod_path,
        module_index: mod_idx,
        interface: WitInterfaceId::parse(interface_name),
        direction: WitDirection::Export,
        scope: boundary,
        item_name: Some(item_name.to_string()),
        core_symbol: entity.export_name,
        canonical_op_index: Some(*canonical_index),
    });

    let entry = module_agg
        .entry((
            mod_idx,
            interface_name.to_string(),
            WitDirection::Export,
            boundary,
        ))
        .or_insert_with(|| (BTreeSet::new(), Some("lift".to_string())));
    entry.0.insert(item_name.to_string());
}

/// Computes `ScopeHints` for each nested component based on how the parent instantiates
/// and re-exports it.
fn compute_child_hints(
    parent_scope: &ComponentScope,
    parent_hints: &ScopeHints,
    nested_count: usize,
) -> Vec<ScopeHints> {
    let mut hints: Vec<ScopeHints> = (0..nested_count).map(|_| ScopeHints::default()).collect();
    if nested_count == 0 {
        return hints;
    }

    // Track which parent component instances are host-originated imports.
    let is_host_comp_instance = |idx: u32| -> bool {
        let deref = parent_scope.deref_component_instance(idx);
        match parent_scope.component_instances.get(deref as usize) {
            Some(ComponentInstanceOrigin::Imported { import_name, .. }) => {
                parent_hints.import_scope(import_name) == BoundaryScope::Host
            }
            _ => false,
        }
    };

    let is_host_comp_func = |idx: u32| -> bool {
        let deref = parent_scope.deref_component_func(idx);
        match parent_scope.component_funcs.get(deref as usize) {
            Some(ComponentFuncOrigin::Imported { import_name, .. }) => {
                parent_hints.import_scope(import_name) == BoundaryScope::Host
            }
            Some(ComponentFuncOrigin::InstanceExport { instance_index, .. }) => {
                is_host_comp_instance(*instance_index)
            }
            _ => false,
        }
    };

    // 1. Check instantiation arguments passed into each nested component.
    for comp_inst in &parent_scope.component_instances {
        if let ComponentInstanceOrigin::Instantiate {
            component_index,
            args,
            ..
        } = comp_inst
            && let Some((local_comp_idx, _)) = parent_scope.resolve_component(*component_index, 0)
            && let Some(child_hint) = hints.get_mut(local_comp_idx as usize)
        {
            for arg in args {
                let from_host = match arg.kind {
                    ComponentItemKind::Instance => is_host_comp_instance(arg.index),
                    ComponentItemKind::Func => is_host_comp_func(arg.index),
                    _ => false,
                };
                if from_host {
                    child_hint.host_imports.insert(arg.name.clone());
                }
            }
        }
    }

    // 2. Check which exports of nested component instances are re-exported at parent's host boundary.
    for exp in &parent_scope.raw_exports {
        if parent_hints.export_scope(&exp.name) != BoundaryScope::Host {
            continue;
        }
        match exp.kind {
            ComponentItemKind::Instance => {
                let deref = parent_scope.deref_component_instance(exp.item_index);
                match parent_scope.component_instances.get(deref as usize) {
                    Some(ComponentInstanceOrigin::Instantiate {
                        component_index, ..
                    }) => {
                        if let Some((local_comp_idx, _)) =
                            parent_scope.resolve_component(*component_index, 0)
                            && let Some(child_hint) = hints.get_mut(local_comp_idx as usize)
                        {
                            child_hint.all_exports_host = true;
                        }
                    }
                    Some(ComponentInstanceOrigin::InstanceExport {
                        instance_index,
                        export_name,
                        ..
                    }) => {
                        let base_inst = parent_scope.deref_component_instance(*instance_index);
                        if let Some(ComponentInstanceOrigin::Instantiate {
                            component_index, ..
                        }) = parent_scope.component_instances.get(base_inst as usize)
                            && let Some((local_comp_idx, _)) =
                                parent_scope.resolve_component(*component_index, 0)
                            && let Some(child_hint) = hints.get_mut(local_comp_idx as usize)
                        {
                            child_hint.host_exports.insert(export_name.clone());
                        }
                    }
                    _ => {}
                }
            }
            ComponentItemKind::Func => {
                let deref = parent_scope.deref_component_func(exp.item_index);
                if let Some(ComponentFuncOrigin::InstanceExport {
                    instance_index,
                    export_name,
                }) = parent_scope.component_funcs.get(deref as usize)
                {
                    let base_inst = parent_scope.deref_component_instance(*instance_index);
                    if let Some(ComponentInstanceOrigin::Instantiate {
                        component_index, ..
                    }) = parent_scope.component_instances.get(base_inst as usize)
                        && let Some((local_comp_idx, _)) =
                            parent_scope.resolve_component(*component_index, 0)
                        && let Some(child_hint) = hints.get_mut(local_comp_idx as usize)
                    {
                        child_hint.host_exports.insert(export_name.clone());
                    }
                }
            }
            _ => {}
        }
    }

    hints
}

fn is_wit_qualified_name(name: &str) -> bool {
    name.contains(':') && name.contains('/')
}

/// Classifies a WIT function export name into `(WitItemKind, Option<resource_name>)`.
fn classify_wit_func_name(name: &str) -> (WitItemKind, Option<String>) {
    if let Some(res) = name.strip_prefix("[constructor]") {
        return (WitItemKind::Constructor, Some(res.to_string()));
    }
    if let Some(rest) = name.strip_prefix("[method]") {
        let res = rest.split('.').next().unwrap_or(rest);
        return (WitItemKind::Method, Some(res.to_string()));
    }
    if let Some(rest) = name.strip_prefix("[static]") {
        let res = rest.split('.').next().unwrap_or(rest);
        return (WitItemKind::Static, Some(res.to_string()));
    }
    (WitItemKind::Func, None)
}

fn extract_import_items(
    scope: &ComponentScope,
    import_name: &str,
    ty_ref: &ParsedTypeRef,
) -> Vec<WitItem> {
    match ty_ref {
        ParsedTypeRef::Instance(ty_idx) => {
            if let Some(ParsedComponentType::Instance(inst_ty)) =
                scope.resolve_component_type(*ty_idx, 0)
            {
                extract_instance_type_items(scope, inst_ty)
            } else {
                Vec::new()
            }
        }
        ParsedTypeRef::Func(ty_idx) => {
            let (kind, resource_name) = classify_wit_func_name(import_name);
            let signature = scope.format_component_type_index(*ty_idx, 0);
            vec![WitItem {
                name: import_name.to_string(),
                kind,
                resource_name,
                signature,
            }]
        }
        _ => Vec::new(),
    }
}

fn extract_export_items(
    scope: &ComponentScope,
    node: &ComponentNode,
    export_name: &str,
    kind: ComponentItemKind,
    item_index: u32,
    ascribed_ty: Option<&ParsedTypeRef>,
) -> Vec<WitItem> {
    // Prefer explicitly ascribed InstanceType when present.
    if let Some(ParsedTypeRef::Instance(ty_idx)) = ascribed_ty
        && let Some(ParsedComponentType::Instance(inst_ty)) =
            scope.resolve_component_type(*ty_idx, 0)
    {
        return extract_instance_type_items(scope, inst_ty);
    }

    match kind {
        ComponentItemKind::Instance => {
            let inst_idx = scope.deref_component_instance(item_index);
            match scope.component_instances.get(inst_idx as usize) {
                Some(ComponentInstanceOrigin::FromExports { exports, .. }) => exports
                    .iter()
                    .filter_map(|se| match se.kind {
                        ComponentItemKind::Func => {
                            let (item_kind, resource_name) = classify_wit_func_name(&se.name);
                            let sig = format_component_func_sig(scope, se.index);
                            Some(WitItem {
                                name: se.name.clone(),
                                kind: item_kind,
                                resource_name,
                                signature: sig,
                            })
                        }
                        ComponentItemKind::Type => {
                            let is_res = matches!(
                                scope.resolve_component_type(se.index, 0),
                                Some(ParsedComponentType::Resource { .. })
                            );
                            Some(WitItem {
                                name: se.name.clone(),
                                kind: if is_res {
                                    WitItemKind::Resource
                                } else {
                                    WitItemKind::Type
                                },
                                resource_name: if is_res { Some(se.name.clone()) } else { None },
                                signature: if is_res {
                                    None
                                } else {
                                    scope.format_component_type_index(se.index, 0)
                                },
                            })
                        }
                        _ => None,
                    })
                    .collect(),
                Some(ComponentInstanceOrigin::Instantiate {
                    component_index,
                    args,
                    ..
                }) => {
                    // Check nested component's exports first.
                    if let Some((local_comp_idx, _)) = scope.resolve_component(*component_index, 0)
                        && let Some(nested) = node.nested_components.get(local_comp_idx as usize)
                    {
                        let mut items = Vec::new();
                        for child_exp in &nested.exports {
                            if child_exp.kind == ComponentItemKind::Func {
                                let (item_kind, resource_name) =
                                    classify_wit_func_name(&child_exp.name);
                                // Try to recover signature from matching arg passed to shim component.
                                let sig = args
                                    .iter()
                                    .find(|a| {
                                        a.kind == ComponentItemKind::Func
                                            && (a.name == child_exp.name
                                                || a.name.strip_prefix("import-func-")
                                                    == Some(child_exp.name.as_str()))
                                    })
                                    .and_then(|a| format_component_func_sig(scope, a.index));
                                items.push(WitItem {
                                    name: child_exp.name.clone(),
                                    kind: item_kind,
                                    resource_name,
                                    signature: sig,
                                });
                            }
                        }
                        if !items.is_empty() {
                            return items;
                        }
                    }
                    Vec::new()
                }
                Some(ComponentInstanceOrigin::InstanceExport {
                    instance_index,
                    export_name: inner_export_name,
                    ..
                }) => {
                    let base_inst = scope.deref_component_instance(*instance_index);
                    if let Some(ComponentInstanceOrigin::Instantiate {
                        component_index, ..
                    }) = scope.component_instances.get(base_inst as usize)
                        && let Some((local_comp_idx, _)) =
                            scope.resolve_component(*component_index, 0)
                        && let Some(nested) = node.nested_components.get(local_comp_idx as usize)
                        && let Some(iface) = nested.wit_interfaces.iter().find(|w| {
                            w.direction == WitDirection::Export && w.id.raw == *inner_export_name
                        })
                    {
                        return iface.items.clone();
                    }
                    Vec::new()
                }
                Some(ComponentInstanceOrigin::Imported { type_index, .. }) => {
                    if let Some(ParsedComponentType::Instance(inst_ty)) =
                        scope.resolve_component_type(*type_index, 0)
                    {
                        extract_instance_type_items(scope, inst_ty)
                    } else {
                        Vec::new()
                    }
                }
                _ => Vec::new(),
            }
        }
        ComponentItemKind::Func => {
            let (item_kind, resource_name) = classify_wit_func_name(export_name);
            let sig = format_component_func_sig(scope, item_index);
            vec![WitItem {
                name: export_name.to_string(),
                kind: item_kind,
                resource_name,
                signature: sig,
            }]
        }
        _ => Vec::new(),
    }
}

fn format_component_func_sig(scope: &ComponentScope, comp_func_index: u32) -> Option<String> {
    let deref = scope.deref_component_func(comp_func_index);
    match scope.component_funcs.get(deref as usize)? {
        ComponentFuncOrigin::Lift { type_index, .. }
        | ComponentFuncOrigin::Imported { type_index, .. } => {
            scope.format_component_type_index(*type_index, 0)
        }
        _ => None,
    }
}

fn extract_instance_type_items(
    outer_scope: &ComponentScope,
    inst_ty: &ParsedInstanceType,
) -> Vec<WitItem> {
    let mut items = Vec::new();
    for exp in &inst_ty.exports {
        match &exp.ty {
            ParsedTypeRef::TypeSubResource => {
                items.push(WitItem {
                    name: exp.name.clone(),
                    kind: WitItemKind::Resource,
                    resource_name: Some(exp.name.clone()),
                    signature: None,
                });
            }
            ParsedTypeRef::TypeEq(eq_idx) => {
                let sig = format_instance_local_type(outer_scope, inst_ty, *eq_idx, 0);
                items.push(WitItem {
                    name: exp.name.clone(),
                    kind: WitItemKind::Type,
                    resource_name: None,
                    signature: Some(sig),
                });
            }
            ParsedTypeRef::Func(fn_idx) => {
                let (kind, resource_name) = classify_wit_func_name(&exp.name);
                let sig = format_instance_local_type(outer_scope, inst_ty, *fn_idx, 0);
                items.push(WitItem {
                    name: exp.name.clone(),
                    kind,
                    resource_name,
                    signature: Some(sig),
                });
            }
            _ => {}
        }
    }
    items
}

fn format_instance_local_type(
    outer_scope: &ComponentScope,
    inst_ty: &ParsedInstanceType,
    idx: u32,
    depth: usize,
) -> String {
    if depth >= MAX_TYPE_DEPTH {
        return "...".to_string();
    }
    match inst_ty.type_entries.get(idx as usize) {
        Some(ParsedInstanceTypeEntry::ExportedType { name, .. }) => name.clone(),
        Some(ParsedInstanceTypeEntry::OuterAlias { count, index }) => {
            if *count == 1 {
                outer_scope
                    .format_component_type_index(*index, depth + 1)
                    .unwrap_or_else(|| format!("outer::type[{index}]"))
            } else {
                format!("outer({count})::type[{index}]")
            }
        }
        Some(ParsedInstanceTypeEntry::InstanceExportAlias { export_name, .. }) => {
            export_name.clone()
        }
        Some(ParsedInstanceTypeEntry::Defined(ct)) => {
            format_instance_component_type(outer_scope, inst_ty, ct, depth + 1)
        }
        None => format!("type[{idx}]"),
    }
}

fn format_instance_component_type(
    outer_scope: &ComponentScope,
    inst_ty: &ParsedInstanceType,
    ct: &ParsedComponentType,
    depth: usize,
) -> String {
    if depth >= MAX_TYPE_DEPTH {
        return "...".to_string();
    }
    match ct {
        ParsedComponentType::Func(func) => {
            format_instance_func_type(outer_scope, inst_ty, func, depth + 1)
        }
        ParsedComponentType::Defined(def) => {
            format_instance_defined_type(outer_scope, inst_ty, def, depth + 1)
        }
        ParsedComponentType::Resource { rep, .. } => format!("resource<{rep}>"),
        ParsedComponentType::Instance(sub) => format!("instance ({} exports)", sub.exports.len()),
        ParsedComponentType::Component { imports, exports } => format!(
            "component ({} imports, {} exports)",
            imports.len(),
            exports.len()
        ),
    }
}

fn format_instance_func_type(
    outer_scope: &ComponentScope,
    inst_ty: &ParsedInstanceType,
    func: &ParsedFuncType,
    depth: usize,
) -> String {
    let params: Vec<String> = func
        .params
        .iter()
        .map(|(n, v)| {
            let ty_s = format_instance_val_type(outer_scope, inst_ty, v, depth + 1);
            if n.is_empty() {
                ty_s
            } else {
                format!("{n}: {ty_s}")
            }
        })
        .collect();
    let prefix = if func.is_async { "async " } else { "" };
    match &func.result {
        Some(r) => format!(
            "{prefix}({}) -> {}",
            params.join(", "),
            format_instance_val_type(outer_scope, inst_ty, r, depth + 1)
        ),
        None => format!("{prefix}({})", params.join(", ")),
    }
}

fn format_instance_val_type(
    outer_scope: &ComponentScope,
    inst_ty: &ParsedInstanceType,
    v: &ParsedValType,
    depth: usize,
) -> String {
    if depth >= MAX_TYPE_DEPTH {
        return "...".to_string();
    }
    match v {
        ParsedValType::Primitive(p) => p.clone(),
        ParsedValType::Type(idx) => {
            format_instance_local_type(outer_scope, inst_ty, *idx, depth + 1)
        }
    }
}

fn format_instance_defined_type(
    outer_scope: &ComponentScope,
    inst_ty: &ParsedInstanceType,
    def: &ParsedDefinedType,
    depth: usize,
) -> String {
    if depth >= MAX_TYPE_DEPTH {
        return "...".to_string();
    }
    match def {
        ParsedDefinedType::Primitive(p) => p.clone(),
        ParsedDefinedType::Record(fields) => {
            let inner: Vec<String> = fields
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{k}: {}",
                        format_instance_val_type(outer_scope, inst_ty, v, depth + 1)
                    )
                })
                .collect();
            format!("record {{ {} }}", inner.join(", "))
        }
        ParsedDefinedType::Variant(cases) => {
            let inner: Vec<String> = cases
                .iter()
                .map(|(k, v)| match v {
                    Some(t) => format!(
                        "{k}({})",
                        format_instance_val_type(outer_scope, inst_ty, t, depth + 1)
                    ),
                    None => k.clone(),
                })
                .collect();
            format!("variant {{ {} }}", inner.join(", "))
        }
        ParsedDefinedType::List(t) => format!(
            "list<{}>",
            format_instance_val_type(outer_scope, inst_ty, t, depth + 1)
        ),
        ParsedDefinedType::Map(k, v) => format!(
            "map<{}, {}>",
            format_instance_val_type(outer_scope, inst_ty, k, depth + 1),
            format_instance_val_type(outer_scope, inst_ty, v, depth + 1)
        ),
        ParsedDefinedType::FixedLengthList(t, n) => format!(
            "fixed-list<{}, {n}>",
            format_instance_val_type(outer_scope, inst_ty, t, depth + 1)
        ),
        ParsedDefinedType::Tuple(elems) => {
            let inner: Vec<String> = elems
                .iter()
                .map(|t| format_instance_val_type(outer_scope, inst_ty, t, depth + 1))
                .collect();
            format!("tuple<{}>", inner.join(", "))
        }
        ParsedDefinedType::Flags(names) => format!("flags {{ {} }}", names.join(", ")),
        ParsedDefinedType::Enum(names) => format!("enum {{ {} }}", names.join(", ")),
        ParsedDefinedType::Option(t) => format!(
            "option<{}>",
            format_instance_val_type(outer_scope, inst_ty, t, depth + 1)
        ),
        ParsedDefinedType::Result { ok, err } => match (ok, err) {
            (Some(o), Some(e)) => format!(
                "result<{}, {}>",
                format_instance_val_type(outer_scope, inst_ty, o, depth + 1),
                format_instance_val_type(outer_scope, inst_ty, e, depth + 1)
            ),
            (Some(o), None) => format!(
                "result<{}>",
                format_instance_val_type(outer_scope, inst_ty, o, depth + 1)
            ),
            (None, Some(e)) => format!(
                "result<_, {}>",
                format_instance_val_type(outer_scope, inst_ty, e, depth + 1)
            ),
            (None, None) => "result".to_string(),
        },
        ParsedDefinedType::Own(idx) => {
            let name = format_instance_local_type(outer_scope, inst_ty, *idx, depth + 1);
            format!("own<{name}>")
        }
        ParsedDefinedType::Borrow(idx) => {
            let name = format_instance_local_type(outer_scope, inst_ty, *idx, depth + 1);
            format!("borrow<{name}>")
        }
        ParsedDefinedType::Future(t) => match t {
            Some(inner) => format!(
                "future<{}>",
                format_instance_val_type(outer_scope, inst_ty, inner, depth + 1)
            ),
            None => "future".to_string(),
        },
        ParsedDefinedType::Stream(t) => match t {
            Some(inner) => format!(
                "stream<{}>",
                format_instance_val_type(outer_scope, inst_ty, inner, depth + 1)
            ),
            None => "stream".to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::canonical;
    use crate::parser::parse_bytes;
    use crate::wiring;

    fn run_pipeline(bytes: &[u8]) -> ComponentNode {
        let mut report = parse_bytes(bytes).expect("parse component");
        let mut root = report.root_component.take().expect("root component");
        wiring::analyze_component(bytes, &mut root).expect("wiring");
        canonical::analyze_component(bytes, &mut root).expect("canonical");
        analyze_component(bytes, &mut root).expect("wit");
        root
    }

    #[test]
    fn unversioned_wit_and_resource_methods_resolution() {
        let bytes = wat::parse_str(
            r#"
            (component
              (import "acme:demo/store" (instance $store
                (export "bucket" (type (sub resource)))
                (export "[constructor]bucket" (func (param "name" string) (result (own 0))))
                (export "[method]bucket.get" (func (param "self" (borrow 0)) (param "key" string) (result (option string))))
                (export "[static]bucket.version" (func (result u32)))
              ))
              (alias export $store "[static]bucket.version" (func $ver))
              (core func $lower_ver (canon lower (func $ver)))

              (core module $app
                (import "store" "ver" (func $ver (result i32)))
                (func (export "greet") (result i32)
                  call $ver
                )
              )
              (core instance $inst (instantiate $app
                (with "store" (instance (export "ver" (func $lower_ver))))
              ))
              (func $greet (result u32)
                (canon lift (core func $inst "greet"))
              )
              (instance $greeter (export "greet" (func $greet)))
              (export "acme:demo/greeter" (instance $greeter))
            )
            "#,
        )
        .expect("parse wat");

        let root = run_pipeline(&bytes);
        assert_eq!(root.wit_interfaces.len(), 2);

        let store = &root.wit_interfaces[0];
        assert_eq!(store.id.raw, "acme:demo/store");
        assert_eq!(store.id.namespace.as_deref(), Some("acme"));
        assert_eq!(store.id.package.as_deref(), Some("demo"));
        assert_eq!(store.id.interface.as_deref(), Some("store"));
        assert_eq!(store.id.version, None);
        assert_eq!(store.direction, WitDirection::Import);
        assert_eq!(store.scope, BoundaryScope::Host);

        assert_eq!(store.items.len(), 4);
        assert_eq!(store.items[0].kind, WitItemKind::Resource);
        assert_eq!(store.items[0].resource_name.as_deref(), Some("bucket"));
        assert_eq!(store.items[1].kind, WitItemKind::Constructor);
        assert_eq!(store.items[1].resource_name.as_deref(), Some("bucket"));
        assert_eq!(
            store.items[1].signature.as_deref(),
            Some("(name: string) -> own<bucket>")
        );
        assert_eq!(store.items[2].kind, WitItemKind::Method);
        assert_eq!(store.items[2].resource_name.as_deref(), Some("bucket"));
        assert_eq!(
            store.items[2].signature.as_deref(),
            Some("(self: borrow<bucket>, key: string) -> option<string>")
        );
        assert_eq!(store.items[3].kind, WitItemKind::Static);
        assert_eq!(store.items[3].resource_name.as_deref(), Some("bucket"));
        assert_eq!(store.items[3].signature.as_deref(), Some("() -> u32"));

        let greeter = &root.wit_interfaces[1];
        assert_eq!(greeter.id.raw, "acme:demo/greeter");
        assert_eq!(greeter.direction, WitDirection::Export);
        assert_eq!(greeter.scope, BoundaryScope::Host);
        assert_eq!(greeter.items.len(), 1);
        assert_eq!(greeter.items[0].name, "greet");
        assert_eq!(greeter.items[0].signature.as_deref(), Some("() -> u32"));

        // Per-module WIT interfaces on module[0]
        let m0 = &root.core_modules[0];
        assert_eq!(m0.wit_interfaces.len(), 2);
        assert!(
            m0.wit_interfaces
                .iter()
                .any(|w| w.id.raw == "acme:demo/store" && w.direction == WitDirection::Import)
        );
        assert!(
            m0.wit_interfaces
                .iter()
                .any(|w| w.id.raw == "acme:demo/greeter" && w.direction == WitDirection::Export)
        );
    }

    #[test]
    fn host_vs_internal_scope_in_wac_composed_fixture() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../.tmp/fixtures/12-component-wac-composed/component.wasm");
        if !fixture.exists() {
            return;
        }
        let bytes = std::fs::read(&fixture).expect("read fixture 12");
        let root = run_pipeline(&bytes);

        // Root exports acme:app/run@0.1.0 at Host boundary.
        assert_eq!(root.wit_interfaces.len(), 1);
        assert_eq!(root.wit_interfaces[0].id.raw, "acme:app/run@0.1.0");
        assert_eq!(root.wit_interfaces[0].direction, WitDirection::Export);
        assert_eq!(root.wit_interfaces[0].scope, BoundaryScope::Host);
        assert_eq!(root.wit_interfaces[0].id.version.as_deref(), Some("0.1.0"));

        // component[0] (plug) exports acme:math/ops@0.1.0 as Internal.
        let plug = &root.nested_components[0];
        assert_eq!(plug.wit_interfaces.len(), 1);
        assert_eq!(plug.wit_interfaces[0].id.raw, "acme:math/ops@0.1.0");
        assert_eq!(plug.wit_interfaces[0].direction, WitDirection::Export);
        assert_eq!(plug.wit_interfaces[0].scope, BoundaryScope::Internal);
        assert_eq!(plug.core_modules[0].wit_interfaces.len(), 1);
        assert_eq!(
            plug.core_modules[0].wit_interfaces[0].scope,
            BoundaryScope::Internal
        );

        // component[1] (socket) imports acme:math/ops@0.1.0 as Internal and exports acme:app/run@0.1.0 as Host.
        let socket = &root.nested_components[1];
        let math_imp = socket
            .wit_interfaces
            .iter()
            .find(|w| w.id.raw == "acme:math/ops@0.1.0")
            .expect("internal math import");
        assert_eq!(math_imp.direction, WitDirection::Import);
        assert_eq!(math_imp.scope, BoundaryScope::Internal);

        let app_exp = socket
            .wit_interfaces
            .iter()
            .find(|w| w.id.raw == "acme:app/run@0.1.0")
            .expect("host app export");
        assert_eq!(app_exp.direction, WitDirection::Export);
        assert_eq!(app_exp.scope, BoundaryScope::Host);

        let app_mod = &socket.core_modules[0];
        assert!(app_mod.wit_interfaces.iter().any(|w| {
            w.id.raw == "acme:math/ops@0.1.0"
                && w.direction == WitDirection::Import
                && w.scope == BoundaryScope::Internal
        }));
        assert!(app_mod.wit_interfaces.iter().any(|w| {
            w.id.raw == "acme:app/run@0.1.0"
                && w.direction == WitDirection::Export
                && w.scope == BoundaryScope::Host
        }));
    }

    #[test]
    fn wasi_0_2_and_0_3_fixtures_resolve_interfaces_and_versions() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tmp/fixtures");

        let p2 = base.join("10-component-rust-wasip2/component.wasm");
        if p2.exists() {
            let bytes = std::fs::read(&p2).expect("read wasip2");
            let root = run_pipeline(&bytes);
            for expected in [
                "wasi:cli/stdout",
                "wasi:cli/exit",
                "wasi:io/streams",
                "wasi:cli/run",
            ] {
                assert!(
                    root.wit_interfaces
                        .iter()
                        .any(|w| w.id.matches_query(expected)),
                    "missing WASI 0.2 interface {expected}"
                );
            }
            // Verify resource items were extracted from wasi:io/streams.
            let streams = root
                .wit_interfaces
                .iter()
                .find(|w| w.id.matches_query("wasi:io/streams"))
                .expect("wasi:io/streams");
            assert!(
                streams
                    .items
                    .iter()
                    .any(|it| it.kind == WitItemKind::Resource && it.name == "output-stream")
            );
            assert!(streams.items.iter().any(|it| {
                it.kind == WitItemKind::Method
                    && it.resource_name.as_deref() == Some("output-stream")
            }));
            // Verify per-module mapping includes wasi:cli/run on module[0] ($main).
            assert!(
                root.core_modules[0]
                    .wit_interfaces
                    .iter()
                    .any(|w| w.id.matches_query("wasi:cli/run")
                        && w.direction == WitDirection::Export)
            );
        }

        let p3 = base.join("11-component-rust-wasip3/component.wasm");
        if p3.exists() {
            let bytes = std::fs::read(&p3).expect("read wasip3");
            let root = run_pipeline(&bytes);
            for expected in [
                "wasi:cli/stdout@0.3",
                "wasi:cli/exit@0.3",
                "wasi:clocks/monotonic-clock@0.3",
                "wasi:cli/run@0.3",
            ] {
                assert!(
                    root.wit_interfaces
                        .iter()
                        .any(|w| w.id.matches_query(expected)),
                    "missing WASI 0.3 interface {expected}"
                );
            }
            // Verify wasi:cli/stdout@0.3.0 has stream/future WIT signature.
            let stdout = root
                .wit_interfaces
                .iter()
                .find(|w| w.id.matches_query("wasi:cli/stdout@0.3"))
                .expect("wasi:cli/stdout@0.3");
            assert_eq!(stdout.id.namespace.as_deref(), Some("wasi"));
            assert_eq!(stdout.id.package.as_deref(), Some("cli"));
            assert_eq!(stdout.id.interface.as_deref(), Some("stdout"));
            assert!(
                stdout
                    .id
                    .version
                    .as_deref()
                    .unwrap_or("")
                    .starts_with("0.3")
            );
            let write_fn = stdout
                .items
                .iter()
                .find(|it| it.name == "write-via-stream")
                .expect("write-via-stream");
            let sig = write_fn.signature.as_deref().unwrap_or("");
            assert!(sig.contains("stream<u8>"), "unexpected signature: {sig}");
            assert!(sig.contains("future<"), "unexpected signature: {sig}");
        }
    }

    #[test]
    fn full_pipeline_verifies_case07_and_case09_fixtures() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tmp/fixtures");

        let f07 = base.join("07-component-single-canonical/component.wasm");
        if f07.exists() {
            let report = crate::analyze_file(&f07).expect("analyze case 07");
            let root = report.root_component.as_ref().expect("root");
            assert_eq!(root.core_modules.len(), 2);
            assert!(
                root.wit_interfaces
                    .iter()
                    .any(|w| w.id.raw == "acme:demo/log")
            );
            assert!(
                root.wit_interfaces
                    .iter()
                    .any(|w| w.id.raw == "acme:demo/greeter")
            );
            assert!(
                root.core_modules[0]
                    .wit_interfaces
                    .iter()
                    .any(|w| w.id.raw == "acme:demo/log" && w.direction == WitDirection::Import)
            );
            assert!(root.core_modules[0]
                .wit_interfaces
                .iter()
                .any(|w| w.id.raw == "acme:demo/greeter" && w.direction == WitDirection::Export));
        }

        let f09 = base.join("09-component-p1-adapter/component.wasm");
        if f09.exists() {
            let report = crate::analyze_file(&f09).expect("analyze case 09");
            let root = report.root_component.as_ref().expect("root");
            assert_eq!(root.core_modules.len(), 4);
            assert!(
                root.wit_interfaces
                    .iter()
                    .any(|w| w.id.raw == "wasi:cli/stdout@0.2.0")
            );
            // Verify user module (module[2]) got logical WIT tracing through adapter & shim!
            assert!(
                root.core_modules[2]
                    .wit_interfaces
                    .iter()
                    .any(|w| w.id.raw == "wasi:cli/stdout@0.2.0"),
                "expected user module[2] to trace logically to wasi:cli/stdout@0.2.0; got {:?}",
                root.core_modules[2].wit_interfaces
            );
            assert!(
                !root.logical_wit_relations.is_empty(),
                "expected non-empty logical_wit_relations for case 09"
            );
        }
    }
}
