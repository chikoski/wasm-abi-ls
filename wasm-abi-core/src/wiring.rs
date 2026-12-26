use std::collections::HashSet;
use std::ops::Range;

use wasmparser::{
    CanonicalFunction, CanonicalOption, Chunk, ComponentAlias, ComponentDefinedType,
    ComponentExternalKind, ComponentFuncType, ComponentInstance, ComponentOuterAliasKind,
    ComponentType, ComponentTypeDeclaration, ComponentTypeRef, ComponentValType, Encoding,
    ExternalKind, Instance, InstanceTypeDeclaration, Parser, Payload, PrimitiveValType, TypeBounds,
    ValType,
};

use crate::error::AbiError;
use crate::model::{
    ComponentExport, ComponentImport, ComponentInstanceKind, ComponentInstanceNode,
    ComponentItemKind, ComponentNode, CoreEntityRef, CoreInstanceKind, CoreInstanceNode,
    EntityKind, WiringEdge, WiringGraph, WiringSource,
};

const MAX_TRACE_DEPTH: usize = 32;

/// Analyzes Component instantiation, alias tracking, and inter-module wiring graph (Issue #9).
///
/// `full_bytes` is the full input binary; each `ComponentNode`'s exact binary slice is
/// `&full_bytes[node.offset..node.offset + node.byte_size]`.
/// Populates `node.wiring`, `node.imports`, `node.exports`, and recurses into
/// `node.nested_components`.
pub fn analyze_component(full_bytes: &[u8], node: &mut ComponentNode) -> Result<(), AbiError> {
    // Recurse into nested components first so child export metadata is available to parent scopes.
    for nested in &mut node.nested_components {
        analyze_component(full_bytes, nested)?;
    }

    let scope = scan_component_scope(full_bytes, node)?;

    // Populate Component imports.
    node.imports = scope
        .raw_imports
        .iter()
        .enumerate()
        .map(|(i, imp)| ComponentImport {
            index: u32::try_from(i).unwrap_or(u32::MAX),
            name: imp.name.clone(),
            kind: imp.kind,
            type_summary: scope.summarize_type_ref(&imp.ty_ref),
        })
        .collect();

    // Populate Component exports with traced source instance/module metadata.
    node.exports = scope
        .raw_exports
        .iter()
        .enumerate()
        .map(|(i, exp)| {
            let (source_instance_id, source_module_path) =
                scope.resolve_export_source(exp.kind, exp.item_index, node);
            ComponentExport {
                index: u32::try_from(i).unwrap_or(u32::MAX),
                name: exp.name.clone(),
                kind: exp.kind,
                item_index: exp.item_index,
                source_instance_id,
                source_module_path,
            }
        })
        .collect();

    // Build WiringGraph.
    let mut wiring = WiringGraph::default();
    let mut edge_counter: u32 = 0;

    for (idx, inst) in scope.core_instances.iter().enumerate() {
        let index = u32::try_from(idx).unwrap_or(u32::MAX);
        match inst {
            CoreInstanceOrigin::Instantiate {
                id,
                module_index,
                args,
            } => {
                let resolved_mod = scope.resolve_core_module(*module_index, 0);
                let (target_module_index, target_module_path) = match &resolved_mod {
                    Some((local_idx, path)) => (*local_idx, path.clone()),
                    None => (*module_index, format!("external-module[{module_index}]")),
                };

                wiring.core_instances.push(CoreInstanceNode {
                    id: id.clone(),
                    index,
                    kind: CoreInstanceKind::Instantiate {
                        module_index: target_module_index,
                        module_path: target_module_path.clone(),
                    },
                });

                if resolved_mod.is_some() {
                    *wiring
                        .module_instantiation_counts
                        .entry(target_module_index)
                        .or_insert(0) += 1;
                }

                let target_core_module = resolved_mod
                    .as_ref()
                    .and_then(|(local_idx, _)| node.core_modules.get(*local_idx as usize));

                for (import_module, arg_inst_idx) in args {
                    scope.emit_wiring_edges(
                        &mut wiring.edges,
                        &mut edge_counter,
                        &node.path,
                        id,
                        target_module_index,
                        &target_module_path,
                        target_core_module,
                        import_module,
                        *arg_inst_idx,
                    );
                }
            }
            CoreInstanceOrigin::FromExports { id, exports } => {
                wiring.core_instances.push(CoreInstanceNode {
                    id: id.clone(),
                    index,
                    kind: CoreInstanceKind::FromExports {
                        export_count: exports.len(),
                    },
                });
            }
        }
    }

    for (idx, comp_inst) in scope.component_instances.iter().enumerate() {
        let index = u32::try_from(idx).unwrap_or(u32::MAX);
        match comp_inst {
            ComponentInstanceOrigin::Instantiate {
                id,
                component_index,
                ..
            } => {
                let resolved = scope.resolve_component(*component_index, 0);
                let (comp_idx, comp_path) = match resolved {
                    Some((local_idx, path)) => (local_idx, Some(path)),
                    None => (*component_index, None),
                };
                wiring.component_instances.push(ComponentInstanceNode {
                    id: id.clone(),
                    index,
                    kind: ComponentInstanceKind::Instantiate {
                        component_index: comp_idx,
                        component_path: comp_path,
                    },
                });
            }
            ComponentInstanceOrigin::FromExports { id, exports } => {
                wiring.component_instances.push(ComponentInstanceNode {
                    id: id.clone(),
                    index,
                    kind: ComponentInstanceKind::FromExports {
                        export_count: exports.len(),
                    },
                });
            }
            ComponentInstanceOrigin::Imported {
                id, import_name, ..
            } => {
                wiring.component_instances.push(ComponentInstanceNode {
                    id: id.clone(),
                    index,
                    kind: ComponentInstanceKind::Imported {
                        import_name: import_name.clone(),
                    },
                });
            }
            ComponentInstanceOrigin::InstanceExport { .. }
            | ComponentInstanceOrigin::Exported { .. } => {}
        }
    }

    wiring.has_multi_instantiation = wiring
        .module_instantiation_counts
        .values()
        .any(|&count| count > 1);

    node.wiring = wiring;
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared Component Model index-space scanner (`pub(crate)` for canonical & wit)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) enum CoreModuleOrigin {
    Inline { local_index: u32, path: String },
    External,
    Exported { original_index: u32 },
}

#[derive(Debug, Clone)]
pub(crate) struct CoreSyntheticExport {
    pub name: String,
    pub kind: ExternalKind,
    pub index: u32,
}

#[derive(Debug, Clone)]
pub(crate) enum CoreInstanceOrigin {
    Instantiate {
        id: String,
        module_index: u32,
        args: Vec<(String, u32)>,
    },
    FromExports {
        id: String,
        exports: Vec<CoreSyntheticExport>,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum CoreFuncOrigin {
    CoreInstanceExport {
        instance_index: u32,
        export_name: String,
    },
    Canonical {
        canonical_index: u32,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum CoreEntityOrigin {
    CoreInstanceExport {
        instance_index: u32,
        export_name: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum ComponentOrigin {
    Inline { local_index: u32, path: String },
    External,
    Exported { original_index: u32 },
}

#[derive(Debug, Clone)]
pub(crate) struct CompInstArg {
    pub name: String,
    pub kind: ComponentItemKind,
    pub index: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct CompSyntheticExport {
    pub name: String,
    pub kind: ComponentItemKind,
    pub index: u32,
}

#[derive(Debug, Clone)]
pub(crate) enum ComponentInstanceOrigin {
    Instantiate {
        id: String,
        component_index: u32,
        args: Vec<CompInstArg>,
    },
    FromExports {
        id: String,
        exports: Vec<CompSyntheticExport>,
    },
    Imported {
        id: String,
        import_name: String,
        type_index: u32,
    },
    InstanceExport {
        id: String,
        instance_index: u32,
        export_name: String,
    },
    Exported {
        id: String,
        original_index: u32,
        export_name: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum ComponentFuncOrigin {
    Lift {
        canonical_index: u32,
        core_func_index: u32,
        type_index: u32,
    },
    Imported {
        import_name: String,
        type_index: u32,
    },
    InstanceExport {
        instance_index: u32,
        export_name: String,
    },
    Exported {
        original_index: u32,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedTypeRef {
    Module,
    Func(u32),
    Value(ParsedValType),
    TypeEq(u32),
    TypeSubResource,
    Instance(u32),
    Component,
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedValType {
    Primitive(String),
    Type(u32),
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedFuncType {
    pub is_async: bool,
    pub params: Vec<(String, ParsedValType)>,
    pub result: Option<ParsedValType>,
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedDefinedType {
    Primitive(String),
    Record(Vec<(String, ParsedValType)>),
    Variant(Vec<(String, Option<ParsedValType>)>),
    List(ParsedValType),
    Map(ParsedValType, ParsedValType),
    FixedLengthList(ParsedValType, u32),
    Tuple(Vec<ParsedValType>),
    Flags(Vec<String>),
    Enum(Vec<String>),
    Option(ParsedValType),
    Result {
        ok: Option<ParsedValType>,
        err: Option<ParsedValType>,
    },
    Own(u32),
    Borrow(u32),
    Future(Option<ParsedValType>),
    Stream(Option<ParsedValType>),
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedInstanceExportDecl {
    pub name: String,
    pub ty: ParsedTypeRef,
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedInstanceTypeEntry {
    Defined(ParsedComponentType),
    OuterAlias { count: u32, index: u32 },
    InstanceExportAlias { export_name: String },
    ExportedType { name: String },
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedInstanceType {
    pub type_entries: Vec<ParsedInstanceTypeEntry>,
    pub exports: Vec<ParsedInstanceExportDecl>,
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedComponentType {
    Defined(ParsedDefinedType),
    Func(ParsedFuncType),
    Instance(ParsedInstanceType),
    Component {
        imports: Vec<(String, ParsedTypeRef)>,
        exports: Vec<ParsedInstanceExportDecl>,
    },
    Resource {
        rep: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum ComponentTypeOrigin {
    Defined(ParsedComponentType),
    Imported {
        import_name: String,
        ty_ref: ParsedTypeRef,
    },
    InstanceExport {
        instance_index: u32,
        export_name: String,
    },
    Outer {
        count: u32,
        index: u32,
    },
    Exported {
        original_index: u32,
        export_name: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct RawCanonicalOption {
    pub kind: RawCanonicalOptionKind,
}

#[derive(Debug, Clone)]
pub(crate) enum RawCanonicalOptionKind {
    Utf8,
    Utf16,
    CompactUtf16,
    Memory(u32),
    Realloc(u32),
    PostReturn(u32),
    Async,
    Callback(u32),
    CoreType(u32),
    Gc,
}

#[derive(Debug, Clone)]
pub(crate) struct RawCanonicalOp {
    pub canonical_index: u32,
    pub op: String,
    pub is_async: bool,
    pub options: Vec<RawCanonicalOption>,
    pub core_func_index: Option<u32>,
    pub component_func_index: Option<u32>,
    pub resource_type_index: Option<u32>,
    pub type_index: Option<u32>,
    pub waitable_memory_index: Option<u32>,
}

#[derive(Debug, Clone)]
pub(crate) struct RawComponentImport {
    pub name: String,
    pub kind: ComponentItemKind,
    pub ty_ref: ParsedTypeRef,
}

#[derive(Debug, Clone)]
pub(crate) struct RawComponentExport {
    pub name: String,
    pub kind: ComponentItemKind,
    pub item_index: u32,
    pub ty_ref: Option<ParsedTypeRef>,
}

/// Complete section-order index spaces for a single Component scope.
#[derive(Debug, Default)]
pub(crate) struct ComponentScope {
    pub core_modules: Vec<CoreModuleOrigin>,
    pub core_instances: Vec<CoreInstanceOrigin>,
    pub core_funcs: Vec<CoreFuncOrigin>,
    pub core_tables: Vec<CoreEntityOrigin>,
    pub core_memories: Vec<CoreEntityOrigin>,
    pub core_globals: Vec<CoreEntityOrigin>,
    pub core_tags: Vec<CoreEntityOrigin>,
    pub components: Vec<ComponentOrigin>,
    pub component_instances: Vec<ComponentInstanceOrigin>,
    pub component_funcs: Vec<ComponentFuncOrigin>,
    pub component_types: Vec<ComponentTypeOrigin>,
    pub component_value_count: u32,
    pub raw_canonicals: Vec<RawCanonicalOp>,
    pub raw_imports: Vec<RawComponentImport>,
    pub raw_exports: Vec<RawComponentExport>,
}

/// Parses the top-level sections of a single ComponentNode in exact binary order.
pub(crate) fn scan_component_scope(
    full_bytes: &[u8],
    node: &ComponentNode,
) -> Result<ComponentScope, AbiError> {
    let end = node.offset.saturating_add(node.byte_size);
    if node.offset > end || end > full_bytes.len() {
        return Err(AbiError::UnexpectedEof {
            offset: node.offset,
            message: "component byte range exceeds input length".to_string(),
        });
    }

    let comp_bytes = &full_bytes[node.offset..end];
    let mut scope = ComponentScope::default();
    let mut parser = Parser::new(0);
    let mut pos: usize = 0;
    let mut inline_module_idx: u32 = 0;
    let mut inline_component_idx: u32 = 0;

    loop {
        let remaining = &comp_bytes[pos..];
        let chunk = parser
            .parse(remaining, true)
            .map_err(|err| shift_error_offset(AbiError::from_wasmparser(err), node.offset))?;

        let (consumed, payload) = match chunk {
            Chunk::Parsed { consumed, payload } => (consumed, payload),
            Chunk::NeedMoreData(_) => {
                return Err(AbiError::UnexpectedEof {
                    offset: node.offset.saturating_add(pos),
                    message: "unexpected end of component binary".to_string(),
                });
            }
        };

        match payload {
            Payload::Version { encoding, .. } => {
                if encoding != Encoding::Component {
                    return Err(AbiError::Malformed {
                        offset: node.offset.saturating_add(pos),
                        message: "expected WebAssembly Component encoding".to_string(),
                    });
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ModuleSection {
                unchecked_range, ..
            } => {
                let (_, u_end) = checked_subrange(unchecked_range, comp_bytes.len(), node.offset)?;
                let mod_path = node
                    .core_modules
                    .get(inline_module_idx as usize)
                    .map(|m| m.path.clone())
                    .unwrap_or_else(|| scoped_id(&node.path, "module", inline_module_idx));
                scope.core_modules.push(CoreModuleOrigin::Inline {
                    local_index: inline_module_idx,
                    path: mod_path,
                });
                inline_module_idx = inline_module_idx.saturating_add(1);
                pos = u_end;
            }
            Payload::ComponentSection {
                unchecked_range, ..
            } => {
                let (_, u_end) = checked_subrange(unchecked_range, comp_bytes.len(), node.offset)?;
                let comp_path = node
                    .nested_components
                    .get(inline_component_idx as usize)
                    .map(|c| c.path.clone())
                    .unwrap_or_else(|| scoped_id(&node.path, "component", inline_component_idx));
                scope.components.push(ComponentOrigin::Inline {
                    local_index: inline_component_idx,
                    path: comp_path,
                });
                inline_component_idx = inline_component_idx.saturating_add(1);
                pos = u_end;
            }
            Payload::InstanceSection(reader) => {
                for item in reader {
                    let inst = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), node.offset)
                    })?;
                    let idx = u32::try_from(scope.core_instances.len()).unwrap_or(u32::MAX);
                    let id = scoped_id(&node.path, "core_inst", idx);
                    match inst {
                        Instance::Instantiate { module_index, args } => {
                            let parsed_args =
                                args.iter().map(|a| (a.name.to_string(), a.index)).collect();
                            scope.core_instances.push(CoreInstanceOrigin::Instantiate {
                                id,
                                module_index,
                                args: parsed_args,
                            });
                        }
                        Instance::FromExports(exports) => {
                            let parsed_exports = exports
                                .iter()
                                .map(|e| CoreSyntheticExport {
                                    name: e.name.to_string(),
                                    kind: e.kind,
                                    index: e.index,
                                })
                                .collect();
                            scope.core_instances.push(CoreInstanceOrigin::FromExports {
                                id,
                                exports: parsed_exports,
                            });
                        }
                    }
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentInstanceSection(reader) => {
                for item in reader {
                    let inst = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), node.offset)
                    })?;
                    let idx = u32::try_from(scope.component_instances.len()).unwrap_or(u32::MAX);
                    let id = scoped_id(&node.path, "comp_inst", idx);
                    match inst {
                        ComponentInstance::Instantiate {
                            component_index,
                            args,
                        } => {
                            let parsed_args = args
                                .iter()
                                .map(|a| CompInstArg {
                                    name: a.name.to_string(),
                                    kind: map_external_kind(a.kind),
                                    index: a.index,
                                })
                                .collect();
                            scope
                                .component_instances
                                .push(ComponentInstanceOrigin::Instantiate {
                                    id,
                                    component_index,
                                    args: parsed_args,
                                });
                        }
                        ComponentInstance::FromExports(exports) => {
                            let parsed_exports = exports
                                .iter()
                                .map(|e| CompSyntheticExport {
                                    name: e.name.full_name().into_owned(),
                                    kind: map_external_kind(e.kind),
                                    index: e.index,
                                })
                                .collect();
                            scope
                                .component_instances
                                .push(ComponentInstanceOrigin::FromExports {
                                    id,
                                    exports: parsed_exports,
                                });
                        }
                    }
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentAliasSection(reader) => {
                for item in reader {
                    let alias = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), node.offset)
                    })?;
                    match alias {
                        ComponentAlias::InstanceExport {
                            kind,
                            instance_index,
                            name,
                        } => {
                            let export_name = name.to_string();
                            match kind {
                                ComponentExternalKind::Module => {
                                    scope.core_modules.push(CoreModuleOrigin::External);
                                }
                                ComponentExternalKind::Func => {
                                    scope.component_funcs.push(
                                        ComponentFuncOrigin::InstanceExport {
                                            instance_index,
                                            export_name,
                                        },
                                    );
                                }
                                ComponentExternalKind::Value => {
                                    scope.component_value_count =
                                        scope.component_value_count.saturating_add(1);
                                }
                                ComponentExternalKind::Type => {
                                    scope.component_types.push(
                                        ComponentTypeOrigin::InstanceExport {
                                            instance_index,
                                            export_name,
                                        },
                                    );
                                }
                                ComponentExternalKind::Instance => {
                                    let idx = u32::try_from(scope.component_instances.len())
                                        .unwrap_or(u32::MAX);
                                    let id = scoped_id(&node.path, "comp_inst", idx);
                                    scope.component_instances.push(
                                        ComponentInstanceOrigin::InstanceExport {
                                            id,
                                            instance_index,
                                            export_name,
                                        },
                                    );
                                }
                                ComponentExternalKind::Component => {
                                    scope.components.push(ComponentOrigin::External);
                                }
                            }
                        }
                        ComponentAlias::CoreInstanceExport {
                            kind,
                            instance_index,
                            name,
                        } => {
                            let export_name = name.to_string();
                            match kind {
                                ExternalKind::Func | ExternalKind::FuncExact => {
                                    scope.core_funcs.push(CoreFuncOrigin::CoreInstanceExport {
                                        instance_index,
                                        export_name,
                                    });
                                }
                                ExternalKind::Table => {
                                    scope
                                        .core_tables
                                        .push(CoreEntityOrigin::CoreInstanceExport {
                                            instance_index,
                                            export_name,
                                        });
                                }
                                ExternalKind::Memory => {
                                    scope.core_memories.push(
                                        CoreEntityOrigin::CoreInstanceExport {
                                            instance_index,
                                            export_name,
                                        },
                                    );
                                }
                                ExternalKind::Global => {
                                    scope
                                        .core_globals
                                        .push(CoreEntityOrigin::CoreInstanceExport {
                                            instance_index,
                                            export_name,
                                        });
                                }
                                ExternalKind::Tag => {
                                    scope.core_tags.push(CoreEntityOrigin::CoreInstanceExport {
                                        instance_index,
                                        export_name,
                                    });
                                }
                            }
                        }
                        ComponentAlias::Outer { kind, count, index } => match kind {
                            ComponentOuterAliasKind::CoreModule => {
                                scope.core_modules.push(CoreModuleOrigin::External);
                            }
                            ComponentOuterAliasKind::CoreType => {}
                            ComponentOuterAliasKind::Type => {
                                scope
                                    .component_types
                                    .push(ComponentTypeOrigin::Outer { count, index });
                            }
                            ComponentOuterAliasKind::Component => {
                                scope.components.push(ComponentOrigin::External);
                            }
                        },
                    }
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentTypeSection(reader) => {
                for item in reader {
                    let ty = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), node.offset)
                    })?;
                    scope
                        .component_types
                        .push(ComponentTypeOrigin::Defined(convert_component_type(&ty)));
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentCanonicalSection(reader) => {
                for item in reader {
                    let func = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), node.offset)
                    })?;
                    let canonical_index =
                        u32::try_from(scope.raw_canonicals.len()).unwrap_or(u32::MAX);
                    let raw = parse_canonical_function(canonical_index, &func);

                    match &func {
                        CanonicalFunction::Lift {
                            core_func_index,
                            type_index,
                            ..
                        } => {
                            scope.component_funcs.push(ComponentFuncOrigin::Lift {
                                canonical_index,
                                core_func_index: *core_func_index,
                                type_index: *type_index,
                            });
                        }
                        _ => {
                            scope
                                .core_funcs
                                .push(CoreFuncOrigin::Canonical { canonical_index });
                        }
                    }

                    scope.raw_canonicals.push(raw);
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentImportSection(reader) => {
                for item in reader {
                    let imp = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), node.offset)
                    })?;
                    let name = imp.name.full_name().into_owned();
                    let kind = map_external_kind(imp.ty.kind());
                    let ty_ref = convert_type_ref(&imp.ty);

                    match imp.ty {
                        ComponentTypeRef::Module(_) => {
                            scope.core_modules.push(CoreModuleOrigin::External);
                        }
                        ComponentTypeRef::Func(type_index) => {
                            scope.component_funcs.push(ComponentFuncOrigin::Imported {
                                import_name: name.clone(),
                                type_index,
                            });
                        }
                        ComponentTypeRef::Value(_) => {
                            scope.component_value_count =
                                scope.component_value_count.saturating_add(1);
                        }
                        ComponentTypeRef::Type(_) => {
                            scope.component_types.push(ComponentTypeOrigin::Imported {
                                import_name: name.clone(),
                                ty_ref: ty_ref.clone(),
                            });
                        }
                        ComponentTypeRef::Instance(type_index) => {
                            let idx =
                                u32::try_from(scope.component_instances.len()).unwrap_or(u32::MAX);
                            let id = scoped_id(&node.path, "comp_inst", idx);
                            scope
                                .component_instances
                                .push(ComponentInstanceOrigin::Imported {
                                    id,
                                    import_name: name.clone(),
                                    type_index,
                                });
                        }
                        ComponentTypeRef::Component(_) => {
                            scope.components.push(ComponentOrigin::External);
                        }
                    }

                    scope
                        .raw_imports
                        .push(RawComponentImport { name, kind, ty_ref });
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentExportSection(reader) => {
                for item in reader {
                    let exp = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), node.offset)
                    })?;
                    let name = exp.name.full_name().into_owned();
                    let kind = map_external_kind(exp.kind);
                    let ty_ref = exp.ty.as_ref().map(convert_type_ref);

                    // Component Model spec: every export appends a new item to its index space.
                    match exp.kind {
                        ComponentExternalKind::Module => {
                            scope.core_modules.push(CoreModuleOrigin::Exported {
                                original_index: exp.index,
                            });
                        }
                        ComponentExternalKind::Func => {
                            scope.component_funcs.push(ComponentFuncOrigin::Exported {
                                original_index: exp.index,
                            });
                        }
                        ComponentExternalKind::Value => {
                            scope.component_value_count =
                                scope.component_value_count.saturating_add(1);
                        }
                        ComponentExternalKind::Type => {
                            scope.component_types.push(ComponentTypeOrigin::Exported {
                                original_index: exp.index,
                                export_name: name.clone(),
                            });
                        }
                        ComponentExternalKind::Instance => {
                            let idx =
                                u32::try_from(scope.component_instances.len()).unwrap_or(u32::MAX);
                            let id = scoped_id(&node.path, "comp_inst", idx);
                            scope
                                .component_instances
                                .push(ComponentInstanceOrigin::Exported {
                                    id,
                                    original_index: exp.index,
                                    export_name: name.clone(),
                                });
                        }
                        ComponentExternalKind::Component => {
                            scope.components.push(ComponentOrigin::Exported {
                                original_index: exp.index,
                            });
                        }
                    }

                    scope.raw_exports.push(RawComponentExport {
                        name,
                        kind,
                        item_index: exp.index,
                        ty_ref,
                    });
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentStartSection { start, .. } => {
                scope.component_value_count =
                    scope.component_value_count.saturating_add(start.results);
                pos = pos.saturating_add(consumed);
            }
            Payload::End(_) => break,
            _ => {
                pos = pos.saturating_add(consumed);
            }
        }
    }

    Ok(scope)
}

impl ComponentScope {
    /// Resolves a Core module index (following exported aliases) to its inline `(local_index, path)`.
    pub(crate) fn resolve_core_module(
        &self,
        module_index: u32,
        depth: usize,
    ) -> Option<(u32, String)> {
        if depth >= MAX_TRACE_DEPTH {
            return None;
        }
        match self.core_modules.get(module_index as usize)? {
            CoreModuleOrigin::Inline { local_index, path } => Some((*local_index, path.clone())),
            CoreModuleOrigin::Exported { original_index } => {
                self.resolve_core_module(*original_index, depth + 1)
            }
            CoreModuleOrigin::External => None,
        }
    }

    /// Resolves a Component index (following exported aliases) to its inline `(local_index, path)`.
    pub(crate) fn resolve_component(
        &self,
        component_index: u32,
        depth: usize,
    ) -> Option<(u32, String)> {
        if depth >= MAX_TRACE_DEPTH {
            return None;
        }
        match self.components.get(component_index as usize)? {
            ComponentOrigin::Inline { local_index, path } => Some((*local_index, path.clone())),
            ComponentOrigin::Exported { original_index } => {
                self.resolve_component(*original_index, depth + 1)
            }
            ComponentOrigin::External => None,
        }
    }

    /// Resolves a Core function index to a `CoreEntityRef` with owning module/instance/export info.
    pub(crate) fn resolve_core_func(
        &self,
        core_func_index: u32,
        node: &ComponentNode,
    ) -> CoreEntityRef {
        self.resolve_core_func_inner(core_func_index, node, 0)
    }

    fn resolve_core_func_inner(
        &self,
        core_func_index: u32,
        node: &ComponentNode,
        depth: usize,
    ) -> CoreEntityRef {
        if depth >= MAX_TRACE_DEPTH {
            return CoreEntityRef {
                module_index: None,
                module_path: None,
                instance_id: None,
                entity_index: core_func_index,
                export_name: None,
            };
        }
        match self.core_funcs.get(core_func_index as usize) {
            Some(CoreFuncOrigin::CoreInstanceExport {
                instance_index,
                export_name,
            }) => self.resolve_core_instance_export_ref(
                *instance_index,
                export_name,
                EntityKind::Func,
                core_func_index,
                node,
                depth + 1,
            ),
            _ => CoreEntityRef {
                module_index: None,
                module_path: None,
                instance_id: None,
                entity_index: core_func_index,
                export_name: None,
            },
        }
    }

    /// Resolves a Core memory index to a `CoreEntityRef` with owning module/instance/export info.
    pub(crate) fn resolve_core_memory(
        &self,
        core_mem_index: u32,
        node: &ComponentNode,
    ) -> CoreEntityRef {
        self.resolve_core_entity_inner(
            &self.core_memories,
            core_mem_index,
            EntityKind::Memory,
            node,
            0,
        )
    }

    fn resolve_core_entity_inner(
        &self,
        space: &[CoreEntityOrigin],
        entity_index: u32,
        kind: EntityKind,
        node: &ComponentNode,
        depth: usize,
    ) -> CoreEntityRef {
        if depth >= MAX_TRACE_DEPTH {
            return CoreEntityRef {
                module_index: None,
                module_path: None,
                instance_id: None,
                entity_index,
                export_name: None,
            };
        }
        match space.get(entity_index as usize) {
            Some(CoreEntityOrigin::CoreInstanceExport {
                instance_index,
                export_name,
            }) => self.resolve_core_instance_export_ref(
                *instance_index,
                export_name,
                kind,
                entity_index,
                node,
                depth + 1,
            ),
            None => CoreEntityRef {
                module_index: None,
                module_path: None,
                instance_id: None,
                entity_index,
                export_name: None,
            },
        }
    }

    fn resolve_core_instance_export_ref(
        &self,
        instance_index: u32,
        export_name: &str,
        expected_kind: EntityKind,
        fallback_index: u32,
        node: &ComponentNode,
        depth: usize,
    ) -> CoreEntityRef {
        if depth >= MAX_TRACE_DEPTH {
            return CoreEntityRef {
                module_index: None,
                module_path: None,
                instance_id: None,
                entity_index: fallback_index,
                export_name: Some(export_name.to_string()),
            };
        }
        match self.core_instances.get(instance_index as usize) {
            Some(CoreInstanceOrigin::Instantiate {
                id, module_index, ..
            }) => {
                let (mod_idx, mod_path, inner_entity_idx) =
                    match self.resolve_core_module(*module_index, 0) {
                        Some((local_idx, path)) => {
                            let found_idx = node
                                .core_modules
                                .get(local_idx as usize)
                                .and_then(|m| {
                                    m.exports
                                        .iter()
                                        .find(|e| e.name == export_name && e.kind == expected_kind)
                                        .map(|e| e.index)
                                })
                                .unwrap_or(fallback_index);
                            (Some(local_idx), Some(path), found_idx)
                        }
                        None => (None, None, fallback_index),
                    };
                CoreEntityRef {
                    module_index: mod_idx,
                    module_path: mod_path,
                    instance_id: Some(id.clone()),
                    entity_index: inner_entity_idx,
                    export_name: Some(export_name.to_string()),
                }
            }
            Some(CoreInstanceOrigin::FromExports { id, exports }) => {
                if let Some(exp) = exports.iter().find(|e| e.name == export_name) {
                    match exp.kind {
                        ExternalKind::Func | ExternalKind::FuncExact => {
                            return self.resolve_core_func_inner(exp.index, node, depth + 1);
                        }
                        ExternalKind::Memory => {
                            return self.resolve_core_entity_inner(
                                &self.core_memories,
                                exp.index,
                                EntityKind::Memory,
                                node,
                                depth + 1,
                            );
                        }
                        ExternalKind::Table => {
                            return self.resolve_core_entity_inner(
                                &self.core_tables,
                                exp.index,
                                EntityKind::Table,
                                node,
                                depth + 1,
                            );
                        }
                        ExternalKind::Global => {
                            return self.resolve_core_entity_inner(
                                &self.core_globals,
                                exp.index,
                                EntityKind::Global,
                                node,
                                depth + 1,
                            );
                        }
                        ExternalKind::Tag => {
                            return self.resolve_core_entity_inner(
                                &self.core_tags,
                                exp.index,
                                EntityKind::Tag,
                                node,
                                depth + 1,
                            );
                        }
                    }
                }
                CoreEntityRef {
                    module_index: None,
                    module_path: None,
                    instance_id: Some(id.clone()),
                    entity_index: fallback_index,
                    export_name: Some(export_name.to_string()),
                }
            }
            None => CoreEntityRef {
                module_index: None,
                module_path: None,
                instance_id: None,
                entity_index: fallback_index,
                export_name: Some(export_name.to_string()),
            },
        }
    }

    /// Traces a Component function index to `(target_interface, target_item)` when it originates
    /// from an imported or nested-component interface.
    pub(crate) fn trace_component_func_target(
        &self,
        func_index: u32,
        depth: usize,
    ) -> (Option<String>, Option<String>) {
        if depth >= MAX_TRACE_DEPTH {
            return (None, None);
        }
        match self.component_funcs.get(func_index as usize) {
            Some(ComponentFuncOrigin::Imported { import_name, .. }) => {
                (None, Some(import_name.clone()))
            }
            Some(ComponentFuncOrigin::InstanceExport {
                instance_index,
                export_name,
            }) => {
                let iface = self.trace_component_instance_name(*instance_index, depth + 1);
                (iface, Some(export_name.clone()))
            }
            Some(ComponentFuncOrigin::Exported { original_index, .. }) => {
                self.trace_component_func_target(*original_index, depth + 1)
            }
            Some(ComponentFuncOrigin::Lift { .. }) | None => (None, None),
        }
    }

    /// Traces a Component type index (e.g. a resource type) to `(target_interface, target_item)`.
    pub(crate) fn trace_component_type_target(
        &self,
        type_index: u32,
        depth: usize,
    ) -> (Option<String>, Option<String>) {
        if depth >= MAX_TRACE_DEPTH {
            return (None, None);
        }
        match self.component_types.get(type_index as usize) {
            Some(ComponentTypeOrigin::Imported { import_name, .. }) => {
                (None, Some(import_name.clone()))
            }
            Some(ComponentTypeOrigin::InstanceExport {
                instance_index,
                export_name,
            }) => {
                let iface = self.trace_component_instance_name(*instance_index, depth + 1);
                (iface, Some(export_name.clone()))
            }
            Some(ComponentTypeOrigin::Exported { original_index, .. }) => {
                self.trace_component_type_target(*original_index, depth + 1)
            }
            Some(ComponentTypeOrigin::Defined(_))
            | Some(ComponentTypeOrigin::Outer { .. })
            | None => (None, None),
        }
    }

    /// Traces a Component instance index to its interface/import/export name if known.
    pub(crate) fn trace_component_instance_name(
        &self,
        instance_index: u32,
        depth: usize,
    ) -> Option<String> {
        if depth >= MAX_TRACE_DEPTH {
            return None;
        }
        match self.component_instances.get(instance_index as usize)? {
            ComponentInstanceOrigin::Imported { import_name, .. } => Some(import_name.clone()),
            ComponentInstanceOrigin::InstanceExport { export_name, .. } => {
                Some(export_name.clone())
            }
            ComponentInstanceOrigin::Exported {
                original_index,
                export_name,
                ..
            } => self
                .trace_component_instance_name(*original_index, depth + 1)
                .or_else(|| Some(export_name.clone())),
            ComponentInstanceOrigin::Instantiate { id, .. }
            | ComponentInstanceOrigin::FromExports { id, .. } => Some(id.clone()),
        }
    }

    /// Follows `Exported` wrappers on a Component instance index to its underlying definition index.
    pub(crate) fn deref_component_instance(&self, mut idx: u32) -> u32 {
        for _ in 0..MAX_TRACE_DEPTH {
            match self.component_instances.get(idx as usize) {
                Some(ComponentInstanceOrigin::Exported { original_index, .. }) => {
                    idx = *original_index;
                }
                _ => break,
            }
        }
        idx
    }

    /// Follows `Exported` wrappers on a Component func index to its underlying definition.
    pub(crate) fn deref_component_func(&self, mut idx: u32) -> u32 {
        for _ in 0..MAX_TRACE_DEPTH {
            match self.component_funcs.get(idx as usize) {
                Some(ComponentFuncOrigin::Exported { original_index, .. }) => {
                    idx = *original_index;
                }
                _ => break,
            }
        }
        idx
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_wiring_edges(
        &self,
        edges: &mut Vec<WiringEdge>,
        edge_counter: &mut u32,
        node_path: &str,
        target_instance_id: &str,
        target_module_index: u32,
        target_module_path: &str,
        target_core_module: Option<&crate::model::CoreModuleInfo>,
        import_module: &str,
        arg_core_inst_idx: u32,
    ) {
        match self.core_instances.get(arg_core_inst_idx as usize) {
            Some(CoreInstanceOrigin::Instantiate {
                id, module_index, ..
            }) => {
                let (src_mod_idx, src_mod_path) = match self.resolve_core_module(*module_index, 0) {
                    Some((local_idx, path)) => (local_idx, path),
                    None => (*module_index, format!("external-module[{module_index}]")),
                };
                let matching_imports: Vec<&str> = target_core_module
                    .map(|m| {
                        m.imports
                            .iter()
                            .filter(|imp| imp.module == import_module)
                            .map(|imp| imp.name.as_str())
                            .collect()
                    })
                    .unwrap_or_default();

                if matching_imports.is_empty() {
                    let edge_id = scoped_id(node_path, "edge", *edge_counter);
                    *edge_counter = edge_counter.saturating_add(1);
                    edges.push(WiringEdge {
                        id: edge_id,
                        target_instance_id: target_instance_id.to_string(),
                        target_module_index,
                        target_module_path: target_module_path.to_string(),
                        import_module: import_module.to_string(),
                        import_name: None,
                        source: WiringSource::CoreModuleExport {
                            instance_id: id.clone(),
                            module_index: src_mod_idx,
                            module_path: src_mod_path,
                            export_name: "*".to_string(),
                        },
                    });
                } else {
                    for imp_name in matching_imports {
                        let edge_id = scoped_id(node_path, "edge", *edge_counter);
                        *edge_counter = edge_counter.saturating_add(1);
                        edges.push(WiringEdge {
                            id: edge_id,
                            target_instance_id: target_instance_id.to_string(),
                            target_module_index,
                            target_module_path: target_module_path.to_string(),
                            import_module: import_module.to_string(),
                            import_name: Some(imp_name.to_string()),
                            source: WiringSource::CoreModuleExport {
                                instance_id: id.clone(),
                                module_index: src_mod_idx,
                                module_path: src_mod_path.clone(),
                                export_name: imp_name.to_string(),
                            },
                        });
                    }
                }
            }
            Some(CoreInstanceOrigin::FromExports { id, exports }) => {
                for exp in exports {
                    let source = self.trace_core_export_source(id, exp, 0);
                    let edge_id = scoped_id(node_path, "edge", *edge_counter);
                    *edge_counter = edge_counter.saturating_add(1);
                    edges.push(WiringEdge {
                        id: edge_id,
                        target_instance_id: target_instance_id.to_string(),
                        target_module_index,
                        target_module_path: target_module_path.to_string(),
                        import_module: import_module.to_string(),
                        import_name: Some(exp.name.clone()),
                        source,
                    });
                }
            }
            None => {
                let edge_id = scoped_id(node_path, "edge", *edge_counter);
                *edge_counter = edge_counter.saturating_add(1);
                edges.push(WiringEdge {
                    id: edge_id,
                    target_instance_id: target_instance_id.to_string(),
                    target_module_index,
                    target_module_path: target_module_path.to_string(),
                    import_module: import_module.to_string(),
                    import_name: None,
                    source: WiringSource::Unknown {
                        detail: format!("unresolved core instance index {arg_core_inst_idx}"),
                    },
                });
            }
        }
    }

    fn trace_core_export_source(
        &self,
        synthetic_inst_id: &str,
        exp: &CoreSyntheticExport,
        depth: usize,
    ) -> WiringSource {
        if depth >= MAX_TRACE_DEPTH {
            return WiringSource::SyntheticInstance {
                instance_id: synthetic_inst_id.to_string(),
                export_name: exp.name.clone(),
            };
        }

        match exp.kind {
            ExternalKind::Func | ExternalKind::FuncExact => {
                match self.core_funcs.get(exp.index as usize) {
                    Some(CoreFuncOrigin::CoreInstanceExport {
                        instance_index,
                        export_name,
                    }) => self.trace_core_instance_export(*instance_index, export_name, depth + 1),
                    Some(CoreFuncOrigin::Canonical { canonical_index }) => {
                        self.trace_canonical_wiring_source(*canonical_index)
                    }
                    None => WiringSource::Unknown {
                        detail: format!("unresolved core func index {}", exp.index),
                    },
                }
            }
            ExternalKind::Memory => self.trace_core_entity_wiring(
                &self.core_memories,
                exp.index,
                synthetic_inst_id,
                &exp.name,
                depth + 1,
            ),
            ExternalKind::Table => self.trace_core_entity_wiring(
                &self.core_tables,
                exp.index,
                synthetic_inst_id,
                &exp.name,
                depth + 1,
            ),
            ExternalKind::Global => self.trace_core_entity_wiring(
                &self.core_globals,
                exp.index,
                synthetic_inst_id,
                &exp.name,
                depth + 1,
            ),
            ExternalKind::Tag => self.trace_core_entity_wiring(
                &self.core_tags,
                exp.index,
                synthetic_inst_id,
                &exp.name,
                depth + 1,
            ),
        }
    }

    fn trace_core_entity_wiring(
        &self,
        space: &[CoreEntityOrigin],
        index: u32,
        synthetic_inst_id: &str,
        export_name: &str,
        depth: usize,
    ) -> WiringSource {
        match space.get(index as usize) {
            Some(CoreEntityOrigin::CoreInstanceExport {
                instance_index,
                export_name: inner_name,
            }) => self.trace_core_instance_export(*instance_index, inner_name, depth + 1),
            None => WiringSource::SyntheticInstance {
                instance_id: synthetic_inst_id.to_string(),
                export_name: export_name.to_string(),
            },
        }
    }

    fn trace_core_instance_export(
        &self,
        instance_index: u32,
        export_name: &str,
        depth: usize,
    ) -> WiringSource {
        if depth >= MAX_TRACE_DEPTH {
            return WiringSource::Unknown {
                detail: format!("alias cycle at core instance {instance_index}"),
            };
        }
        match self.core_instances.get(instance_index as usize) {
            Some(CoreInstanceOrigin::Instantiate {
                id, module_index, ..
            }) => {
                let (mod_idx, mod_path) = match self.resolve_core_module(*module_index, 0) {
                    Some((local_idx, path)) => (local_idx, path),
                    None => (*module_index, format!("external-module[{module_index}]")),
                };
                WiringSource::CoreModuleExport {
                    instance_id: id.clone(),
                    module_index: mod_idx,
                    module_path: mod_path,
                    export_name: export_name.to_string(),
                }
            }
            Some(CoreInstanceOrigin::FromExports { id, exports }) => {
                if let Some(inner) = exports.iter().find(|e| e.name == export_name) {
                    self.trace_core_export_source(id, inner, depth + 1)
                } else {
                    WiringSource::SyntheticInstance {
                        instance_id: id.clone(),
                        export_name: export_name.to_string(),
                    }
                }
            }
            None => WiringSource::Unknown {
                detail: format!("unresolved core instance {instance_index}::{export_name}"),
            },
        }
    }

    fn trace_canonical_wiring_source(&self, canonical_index: u32) -> WiringSource {
        let Some(raw) = self.raw_canonicals.get(canonical_index as usize) else {
            return WiringSource::Unknown {
                detail: format!("unresolved canonical op index {canonical_index}"),
            };
        };

        let (target_interface, target_item) = if let Some(func_idx) = raw.component_func_index {
            self.trace_component_func_target(func_idx, 0)
        } else if let Some(res_ty_idx) = raw.resource_type_index {
            self.trace_component_type_target(res_ty_idx, 0)
        } else {
            (None, None)
        };

        WiringSource::CanonicalOp {
            canonical_index,
            op_name: raw.op.clone(),
            target_interface,
            target_item,
        }
    }

    /// Resolves a Component export to `(source_instance_id, source_module_path)`.
    fn resolve_export_source(
        &self,
        kind: ComponentItemKind,
        item_index: u32,
        node: &ComponentNode,
    ) -> (Option<String>, Option<String>) {
        match kind {
            ComponentItemKind::Func => {
                let func_idx = self.deref_component_func(item_index);
                match self.component_funcs.get(func_idx as usize) {
                    Some(ComponentFuncOrigin::Lift {
                        core_func_index, ..
                    }) => {
                        let entity = self.resolve_core_func(*core_func_index, node);
                        (entity.instance_id, entity.module_path)
                    }
                    Some(ComponentFuncOrigin::InstanceExport { instance_index, .. }) => {
                        let inst_idx = self.deref_component_instance(*instance_index);
                        let inst_id = self.component_instance_id(inst_idx);
                        (inst_id, None)
                    }
                    _ => (None, None),
                }
            }
            ComponentItemKind::Instance => {
                let inst_idx = self.deref_component_instance(item_index);
                match self.component_instances.get(inst_idx as usize) {
                    Some(ComponentInstanceOrigin::FromExports { id, exports }) => {
                        let mut module_paths = HashSet::new();
                        let mut core_inst_id = None;
                        for exp in exports {
                            if exp.kind == ComponentItemKind::Func {
                                let (c_id, m_path) =
                                    self.resolve_export_source(exp.kind, exp.index, node);
                                if core_inst_id.is_none() {
                                    core_inst_id = c_id;
                                }
                                if let Some(p) = m_path {
                                    module_paths.insert(p);
                                }
                            }
                        }
                        let single_mod = if module_paths.len() == 1 {
                            module_paths.into_iter().next()
                        } else {
                            None
                        };
                        (core_inst_id.or_else(|| Some(id.clone())), single_mod)
                    }
                    Some(ComponentInstanceOrigin::Instantiate {
                        id,
                        component_index,
                        args,
                    }) => {
                        // First check lifted funcs passed in as args (e.g. wit-component shim components).
                        let mut module_paths = HashSet::new();
                        for arg in args {
                            if arg.kind == ComponentItemKind::Func {
                                let (_, m_path) =
                                    self.resolve_export_source(arg.kind, arg.index, node);
                                if let Some(p) = m_path {
                                    module_paths.insert(p);
                                }
                            }
                        }
                        if module_paths.len() == 1 {
                            return (Some(id.clone()), module_paths.into_iter().next());
                        }
                        // Otherwise check if the instantiated nested component has a single core module.
                        if let Some((local_comp_idx, _)) =
                            self.resolve_component(*component_index, 0)
                            && let Some(nested) =
                                node.nested_components.get(local_comp_idx as usize)
                            && nested.core_modules.len() == 1
                        {
                            return (Some(id.clone()), Some(nested.core_modules[0].path.clone()));
                        }
                        (Some(id.clone()), None)
                    }
                    Some(ComponentInstanceOrigin::InstanceExport {
                        instance_index,
                        export_name,
                        ..
                    }) => {
                        let parent_idx = self.deref_component_instance(*instance_index);
                        let parent_id = self.component_instance_id(parent_idx);
                        // If parent instance is an instantiated nested component, look up its export source.
                        if let Some(ComponentInstanceOrigin::Instantiate {
                            component_index, ..
                        }) = self.component_instances.get(parent_idx as usize)
                            && let Some((local_comp_idx, _)) =
                                self.resolve_component(*component_index, 0)
                            && let Some(nested) =
                                node.nested_components.get(local_comp_idx as usize)
                            && let Some(child_exp) =
                                nested.exports.iter().find(|e| e.name == *export_name)
                        {
                            return (
                                parent_id.or_else(|| child_exp.source_instance_id.clone()),
                                child_exp.source_module_path.clone(),
                            );
                        }
                        (parent_id, None)
                    }
                    Some(ComponentInstanceOrigin::Imported { id, .. }) => (Some(id.clone()), None),
                    _ => (None, None),
                }
            }
            ComponentItemKind::Module => {
                let mod_path = self.resolve_core_module(item_index, 0).map(|(_, p)| p);
                (None, mod_path)
            }
            _ => (None, None),
        }
    }

    pub(crate) fn component_instance_id(&self, idx: u32) -> Option<String> {
        match self.component_instances.get(idx as usize)? {
            ComponentInstanceOrigin::Instantiate { id, .. }
            | ComponentInstanceOrigin::FromExports { id, .. }
            | ComponentInstanceOrigin::Imported { id, .. }
            | ComponentInstanceOrigin::InstanceExport { id, .. }
            | ComponentInstanceOrigin::Exported { id, .. } => Some(id.clone()),
        }
    }

    /// Formats a short human-readable summary of a `ParsedTypeRef` using this scope's type table.
    pub(crate) fn summarize_type_ref(&self, ty_ref: &ParsedTypeRef) -> Option<String> {
        match ty_ref {
            ParsedTypeRef::Module => Some("core module".to_string()),
            ParsedTypeRef::Func(idx) => self.format_component_type_index(*idx, 0),
            ParsedTypeRef::Value(v) => Some(self.format_val_type(v, 0)),
            ParsedTypeRef::TypeSubResource => Some("resource".to_string()),
            ParsedTypeRef::TypeEq(idx) => self.format_component_type_index(*idx, 0),
            ParsedTypeRef::Instance(idx) => match self.resolve_component_type(*idx, 0) {
                Some(ParsedComponentType::Instance(inst)) => {
                    Some(format!("instance ({} exports)", inst.exports.len()))
                }
                _ => Some("instance".to_string()),
            },
            ParsedTypeRef::Component => Some("component".to_string()),
        }
    }

    pub(crate) fn resolve_component_type(
        &self,
        type_index: u32,
        depth: usize,
    ) -> Option<&ParsedComponentType> {
        if depth >= MAX_TRACE_DEPTH {
            return None;
        }
        match self.component_types.get(type_index as usize)? {
            ComponentTypeOrigin::Defined(ty) => Some(ty),
            ComponentTypeOrigin::Exported { original_index, .. } => {
                self.resolve_component_type(*original_index, depth + 1)
            }
            ComponentTypeOrigin::Imported {
                ty_ref: ParsedTypeRef::TypeEq(eq_idx),
                ..
            } => self.resolve_component_type(*eq_idx, depth + 1),
            _ => None,
        }
    }

    pub(crate) fn format_component_type_index(
        &self,
        type_index: u32,
        depth: usize,
    ) -> Option<String> {
        if depth >= MAX_TRACE_DEPTH {
            return Some(format!("type[{type_index}]"));
        }
        match self.component_types.get(type_index as usize)? {
            ComponentTypeOrigin::Defined(ty) => Some(self.format_component_type(ty, depth + 1)),
            ComponentTypeOrigin::Imported {
                import_name,
                ty_ref,
            } => match ty_ref {
                ParsedTypeRef::TypeSubResource => Some(import_name.clone()),
                ParsedTypeRef::TypeEq(eq_idx) => self
                    .format_component_type_index(*eq_idx, depth + 1)
                    .or_else(|| Some(import_name.clone())),
                _ => Some(import_name.clone()),
            },
            ComponentTypeOrigin::InstanceExport { export_name, .. } => Some(export_name.clone()),
            ComponentTypeOrigin::Exported {
                original_index,
                export_name,
            } => self
                .format_component_type_index(*original_index, depth + 1)
                .or_else(|| Some(export_name.clone())),
            ComponentTypeOrigin::Outer { count, index } => {
                Some(format!("outer({count})::type[{index}]"))
            }
        }
    }

    pub(crate) fn format_component_type(&self, ty: &ParsedComponentType, depth: usize) -> String {
        if depth >= MAX_TRACE_DEPTH {
            return "...".to_string();
        }
        match ty {
            ParsedComponentType::Func(func) => self.format_func_type(func, depth + 1),
            ParsedComponentType::Defined(def) => self.format_defined_type(def, depth + 1),
            ParsedComponentType::Instance(inst) => {
                format!("instance ({} exports)", inst.exports.len())
            }
            ParsedComponentType::Component { imports, exports } => {
                format!(
                    "component ({} imports, {} exports)",
                    imports.len(),
                    exports.len()
                )
            }
            ParsedComponentType::Resource { rep, .. } => format!("resource<{rep}>"),
        }
    }

    pub(crate) fn format_func_type(&self, func: &ParsedFuncType, depth: usize) -> String {
        let params: Vec<String> = func
            .params
            .iter()
            .map(|(name, ty)| {
                let ty_s = self.format_val_type(ty, depth + 1);
                if name.is_empty() {
                    ty_s
                } else {
                    format!("{name}: {ty_s}")
                }
            })
            .collect();
        let prefix = if func.is_async { "async " } else { "" };
        match &func.result {
            Some(res) => format!(
                "{prefix}({}) -> {}",
                params.join(", "),
                self.format_val_type(res, depth + 1)
            ),
            None => format!("{prefix}({})", params.join(", ")),
        }
    }

    pub(crate) fn format_val_type(&self, ty: &ParsedValType, depth: usize) -> String {
        if depth >= MAX_TRACE_DEPTH {
            return "...".to_string();
        }
        match ty {
            ParsedValType::Primitive(p) => p.clone(),
            ParsedValType::Type(idx) => self
                .format_component_type_index(*idx, depth + 1)
                .unwrap_or_else(|| format!("type[{idx}]")),
        }
    }

    pub(crate) fn format_defined_type(&self, def: &ParsedDefinedType, depth: usize) -> String {
        if depth >= MAX_TRACE_DEPTH {
            return "...".to_string();
        }
        match def {
            ParsedDefinedType::Primitive(p) => p.clone(),
            ParsedDefinedType::Record(fields) => {
                let inner: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", self.format_val_type(v, depth + 1)))
                    .collect();
                format!("record {{ {} }}", inner.join(", "))
            }
            ParsedDefinedType::Variant(cases) => {
                let inner: Vec<String> = cases
                    .iter()
                    .map(|(k, v)| match v {
                        Some(ty) => format!("{k}({})", self.format_val_type(ty, depth + 1)),
                        None => k.clone(),
                    })
                    .collect();
                format!("variant {{ {} }}", inner.join(", "))
            }
            ParsedDefinedType::List(t) => format!("list<{}>", self.format_val_type(t, depth + 1)),
            ParsedDefinedType::Map(k, v) => format!(
                "map<{}, {}>",
                self.format_val_type(k, depth + 1),
                self.format_val_type(v, depth + 1)
            ),
            ParsedDefinedType::FixedLengthList(t, n) => {
                format!("fixed-list<{}, {n}>", self.format_val_type(t, depth + 1))
            }
            ParsedDefinedType::Tuple(elems) => {
                let inner: Vec<String> = elems
                    .iter()
                    .map(|t| self.format_val_type(t, depth + 1))
                    .collect();
                format!("tuple<{}>", inner.join(", "))
            }
            ParsedDefinedType::Flags(names) => format!("flags {{ {} }}", names.join(", ")),
            ParsedDefinedType::Enum(names) => format!("enum {{ {} }}", names.join(", ")),
            ParsedDefinedType::Option(t) => {
                format!("option<{}>", self.format_val_type(t, depth + 1))
            }
            ParsedDefinedType::Result { ok, err } => match (ok, err) {
                (Some(o), Some(e)) => format!(
                    "result<{}, {}>",
                    self.format_val_type(o, depth + 1),
                    self.format_val_type(e, depth + 1)
                ),
                (Some(o), None) => format!("result<{}>", self.format_val_type(o, depth + 1)),
                (None, Some(e)) => format!("result<_, {}>", self.format_val_type(e, depth + 1)),
                (None, None) => "result".to_string(),
            },
            ParsedDefinedType::Own(idx) => {
                let name = self
                    .format_component_type_index(*idx, depth + 1)
                    .unwrap_or_else(|| format!("type[{idx}]"));
                format!("own<{name}>")
            }
            ParsedDefinedType::Borrow(idx) => {
                let name = self
                    .format_component_type_index(*idx, depth + 1)
                    .unwrap_or_else(|| format!("type[{idx}]"));
                format!("borrow<{name}>")
            }
            ParsedDefinedType::Future(t) => match t {
                Some(inner) => format!("future<{}>", self.format_val_type(inner, depth + 1)),
                None => "future".to_string(),
            },
            ParsedDefinedType::Stream(t) => match t {
                Some(inner) => format!("stream<{}>", self.format_val_type(inner, depth + 1)),
                None => "stream".to_string(),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Conversion helpers
// ---------------------------------------------------------------------------

pub(crate) fn scoped_id(parent: &str, kind: &str, index: u32) -> String {
    if parent == "root" || parent.is_empty() {
        format!("{kind}[{index}]")
    } else {
        format!("{parent}/{kind}[{index}]")
    }
}

fn map_external_kind(kind: ComponentExternalKind) -> ComponentItemKind {
    match kind {
        ComponentExternalKind::Module => ComponentItemKind::Module,
        ComponentExternalKind::Func => ComponentItemKind::Func,
        ComponentExternalKind::Value => ComponentItemKind::Value,
        ComponentExternalKind::Type => ComponentItemKind::Type,
        ComponentExternalKind::Instance => ComponentItemKind::Instance,
        ComponentExternalKind::Component => ComponentItemKind::Component,
    }
}

fn convert_type_ref(ty: &ComponentTypeRef) -> ParsedTypeRef {
    match ty {
        ComponentTypeRef::Module(_) => ParsedTypeRef::Module,
        ComponentTypeRef::Func(idx) => ParsedTypeRef::Func(*idx),
        ComponentTypeRef::Value(v) => ParsedTypeRef::Value(convert_val_type(v)),
        ComponentTypeRef::Type(TypeBounds::Eq(idx)) => ParsedTypeRef::TypeEq(*idx),
        ComponentTypeRef::Type(TypeBounds::SubResource) => ParsedTypeRef::TypeSubResource,
        ComponentTypeRef::Instance(idx) => ParsedTypeRef::Instance(*idx),
        ComponentTypeRef::Component(_) => ParsedTypeRef::Component,
    }
}

fn convert_val_type(v: &ComponentValType) -> ParsedValType {
    match v {
        ComponentValType::Primitive(p) => ParsedValType::Primitive(primitive_to_string(*p)),
        ComponentValType::Type(idx) => ParsedValType::Type(*idx),
    }
}

fn primitive_to_string(p: PrimitiveValType) -> String {
    p.to_string()
}

fn format_core_val_type(v: ValType) -> String {
    match v {
        ValType::I32 => "i32".to_string(),
        ValType::I64 => "i64".to_string(),
        ValType::F32 => "f32".to_string(),
        ValType::F64 => "f64".to_string(),
        ValType::V128 => "v128".to_string(),
        ValType::Ref(r) => format!("{r:?}"),
    }
}

fn convert_component_type(ty: &ComponentType<'_>) -> ParsedComponentType {
    match ty {
        ComponentType::Defined(def) => ParsedComponentType::Defined(convert_defined_type(def)),
        ComponentType::Func(func) => ParsedComponentType::Func(convert_func_type(func)),
        ComponentType::Instance(decls) => {
            ParsedComponentType::Instance(convert_instance_type(decls))
        }
        ComponentType::Component(decls) => {
            let mut imports = Vec::new();
            let mut exports = Vec::new();
            for d in decls {
                match d {
                    ComponentTypeDeclaration::Import(imp) => {
                        imports
                            .push((imp.name.full_name().into_owned(), convert_type_ref(&imp.ty)));
                    }
                    ComponentTypeDeclaration::Export { name, ty } => {
                        exports.push(ParsedInstanceExportDecl {
                            name: name.full_name().into_owned(),
                            ty: convert_type_ref(ty),
                        });
                    }
                    ComponentTypeDeclaration::CoreType(_)
                    | ComponentTypeDeclaration::Type(_)
                    | ComponentTypeDeclaration::Alias(_) => {}
                }
            }
            ParsedComponentType::Component { imports, exports }
        }
        ComponentType::Resource { rep, .. } => ParsedComponentType::Resource {
            rep: format_core_val_type(*rep),
        },
    }
}

fn convert_instance_type(decls: &[InstanceTypeDeclaration<'_>]) -> ParsedInstanceType {
    let mut type_entries = Vec::new();
    let mut exports = Vec::new();
    for decl in decls {
        match decl {
            InstanceTypeDeclaration::Type(ct) => {
                type_entries.push(ParsedInstanceTypeEntry::Defined(convert_component_type(ct)));
            }
            InstanceTypeDeclaration::Alias(alias) => match alias {
                ComponentAlias::Outer {
                    kind: ComponentOuterAliasKind::Type,
                    count,
                    index,
                } => {
                    type_entries.push(ParsedInstanceTypeEntry::OuterAlias {
                        count: *count,
                        index: *index,
                    });
                }
                ComponentAlias::InstanceExport {
                    kind: ComponentExternalKind::Type,
                    name,
                    ..
                } => {
                    type_entries.push(ParsedInstanceTypeEntry::InstanceExportAlias {
                        export_name: name.to_string(),
                    });
                }
                _ => {}
            },
            InstanceTypeDeclaration::Export { name, ty } => {
                let full = name.full_name().into_owned();
                let parsed_ref = convert_type_ref(ty);
                if matches!(ty, ComponentTypeRef::Type(_)) {
                    type_entries.push(ParsedInstanceTypeEntry::ExportedType { name: full.clone() });
                }
                exports.push(ParsedInstanceExportDecl {
                    name: full,
                    ty: parsed_ref,
                });
            }
            InstanceTypeDeclaration::CoreType(_) => {}
        }
    }
    ParsedInstanceType {
        type_entries,
        exports,
    }
}

fn convert_func_type(func: &ComponentFuncType<'_>) -> ParsedFuncType {
    ParsedFuncType {
        is_async: func.async_,
        params: func
            .params
            .iter()
            .map(|(n, t)| ((*n).to_string(), convert_val_type(t)))
            .collect(),
        result: func.result.as_ref().map(convert_val_type),
    }
}

fn convert_defined_type(def: &ComponentDefinedType<'_>) -> ParsedDefinedType {
    match def {
        ComponentDefinedType::Primitive(p) => ParsedDefinedType::Primitive(primitive_to_string(*p)),
        ComponentDefinedType::Record(fields) => ParsedDefinedType::Record(
            fields
                .iter()
                .map(|(k, v)| ((*k).to_string(), convert_val_type(v)))
                .collect(),
        ),
        ComponentDefinedType::Variant(cases) => ParsedDefinedType::Variant(
            cases
                .iter()
                .map(|c| (c.name.to_string(), c.ty.as_ref().map(convert_val_type)))
                .collect(),
        ),
        ComponentDefinedType::List(t) => ParsedDefinedType::List(convert_val_type(t)),
        ComponentDefinedType::Map(k, v) => {
            ParsedDefinedType::Map(convert_val_type(k), convert_val_type(v))
        }
        ComponentDefinedType::FixedLengthList(t, n) => {
            ParsedDefinedType::FixedLengthList(convert_val_type(t), *n)
        }
        ComponentDefinedType::Tuple(elems) => {
            ParsedDefinedType::Tuple(elems.iter().map(convert_val_type).collect())
        }
        ComponentDefinedType::Flags(names) => {
            ParsedDefinedType::Flags(names.iter().map(|s| (*s).to_string()).collect())
        }
        ComponentDefinedType::Enum(names) => {
            ParsedDefinedType::Enum(names.iter().map(|s| (*s).to_string()).collect())
        }
        ComponentDefinedType::Option(t) => ParsedDefinedType::Option(convert_val_type(t)),
        ComponentDefinedType::Result { ok, err } => ParsedDefinedType::Result {
            ok: ok.as_ref().map(convert_val_type),
            err: err.as_ref().map(convert_val_type),
        },
        ComponentDefinedType::Own(idx) => ParsedDefinedType::Own(*idx),
        ComponentDefinedType::Borrow(idx) => ParsedDefinedType::Borrow(*idx),
        ComponentDefinedType::Future(t) => {
            ParsedDefinedType::Future(t.as_ref().map(convert_val_type))
        }
        ComponentDefinedType::Stream(t) => {
            ParsedDefinedType::Stream(t.as_ref().map(convert_val_type))
        }
    }
}

fn convert_canonical_options(opts: &[CanonicalOption]) -> (Vec<RawCanonicalOption>, bool) {
    let mut out = Vec::with_capacity(opts.len());
    let mut is_async = false;
    for opt in opts {
        let kind = match *opt {
            CanonicalOption::UTF8 => RawCanonicalOptionKind::Utf8,
            CanonicalOption::UTF16 => RawCanonicalOptionKind::Utf16,
            CanonicalOption::CompactUTF16 => RawCanonicalOptionKind::CompactUtf16,
            CanonicalOption::Memory(idx) => RawCanonicalOptionKind::Memory(idx),
            CanonicalOption::Realloc(idx) => RawCanonicalOptionKind::Realloc(idx),
            CanonicalOption::PostReturn(idx) => RawCanonicalOptionKind::PostReturn(idx),
            CanonicalOption::Async => {
                is_async = true;
                RawCanonicalOptionKind::Async
            }
            CanonicalOption::Callback(idx) => RawCanonicalOptionKind::Callback(idx),
            CanonicalOption::CoreType(idx) => RawCanonicalOptionKind::CoreType(idx),
            CanonicalOption::Gc => RawCanonicalOptionKind::Gc,
        };
        out.push(RawCanonicalOption { kind });
    }
    (out, is_async)
}

fn parse_canonical_function(canonical_index: u32, func: &CanonicalFunction) -> RawCanonicalOp {
    let mut raw = RawCanonicalOp {
        canonical_index,
        op: String::new(),
        is_async: false,
        options: Vec::new(),
        core_func_index: None,
        component_func_index: None,
        resource_type_index: None,
        type_index: None,
        waitable_memory_index: None,
    };

    match func {
        CanonicalFunction::Lift {
            core_func_index,
            type_index,
            options,
        } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "lift".to_string();
            raw.is_async = is_async;
            raw.options = opts;
            raw.core_func_index = Some(*core_func_index);
            raw.type_index = Some(*type_index);
        }
        CanonicalFunction::Lower {
            func_index,
            options,
        } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "lower".to_string();
            raw.is_async = is_async;
            raw.options = opts;
            raw.component_func_index = Some(*func_index);
        }
        CanonicalFunction::ResourceNew { resource } => {
            raw.op = "resource.new".to_string();
            raw.resource_type_index = Some(*resource);
        }
        CanonicalFunction::ResourceDrop { resource } => {
            raw.op = "resource.drop".to_string();
            raw.resource_type_index = Some(*resource);
        }
        CanonicalFunction::ResourceRep { resource } => {
            raw.op = "resource.rep".to_string();
            raw.resource_type_index = Some(*resource);
        }
        CanonicalFunction::ThreadSpawnRef { func_ty_index } => {
            raw.op = "thread.spawn-ref".to_string();
            raw.type_index = Some(*func_ty_index);
        }
        CanonicalFunction::ThreadSpawnIndirect { func_ty_index, .. } => {
            raw.op = "thread.spawn-indirect".to_string();
            raw.type_index = Some(*func_ty_index);
        }
        CanonicalFunction::ThreadAvailableParallelism => {
            raw.op = "thread.available-parallelism".to_string();
        }
        CanonicalFunction::BackpressureInc => {
            raw.op = "backpressure.inc".to_string();
        }
        CanonicalFunction::BackpressureDec => {
            raw.op = "backpressure.dec".to_string();
        }
        CanonicalFunction::TaskReturn { options, .. } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "task.return".to_string();
            raw.is_async = is_async;
            raw.options = opts;
        }
        CanonicalFunction::TaskCancel => {
            raw.op = "task.cancel".to_string();
        }
        CanonicalFunction::ContextGet { .. } => {
            raw.op = "context.get".to_string();
        }
        CanonicalFunction::ContextSet { .. } => {
            raw.op = "context.set".to_string();
        }
        CanonicalFunction::ThreadYield => {
            raw.op = "thread.yield".to_string();
        }
        CanonicalFunction::SubtaskDrop => {
            raw.op = "subtask.drop".to_string();
        }
        CanonicalFunction::SubtaskCancel { async_ } => {
            raw.op = "subtask.cancel".to_string();
            raw.is_async = *async_;
        }
        CanonicalFunction::StreamNew { ty } => {
            raw.op = "stream.new".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::StreamRead { ty, options } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "stream.read".to_string();
            raw.is_async = is_async;
            raw.options = opts;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::StreamWrite { ty, options } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "stream.write".to_string();
            raw.is_async = is_async;
            raw.options = opts;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::StreamForward { ty } => {
            raw.op = "stream.forward".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::StreamCancelRead { ty, async_ } => {
            raw.op = "stream.cancel-read".to_string();
            raw.is_async = *async_;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::StreamCancelWrite { ty, async_ } => {
            raw.op = "stream.cancel-write".to_string();
            raw.is_async = *async_;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::StreamDropReadable { ty } => {
            raw.op = "stream.drop-readable".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::StreamDropWritable { ty } => {
            raw.op = "stream.drop-writable".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureNew { ty } => {
            raw.op = "future.new".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureRead { ty, options } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "future.read".to_string();
            raw.is_async = is_async;
            raw.options = opts;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureWrite { ty, options } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "future.write".to_string();
            raw.is_async = is_async;
            raw.options = opts;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureForward { ty } => {
            raw.op = "future.forward".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureCancelRead { ty, async_ } => {
            raw.op = "future.cancel-read".to_string();
            raw.is_async = *async_;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureCancelWrite { ty, async_ } => {
            raw.op = "future.cancel-write".to_string();
            raw.is_async = *async_;
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureDropReadable { ty } => {
            raw.op = "future.drop-readable".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::FutureDropWritable { ty } => {
            raw.op = "future.drop-writable".to_string();
            raw.type_index = Some(*ty);
        }
        CanonicalFunction::ErrorContextNew { options } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "error-context.new".to_string();
            raw.is_async = is_async;
            raw.options = opts;
        }
        CanonicalFunction::ErrorContextDebugMessage { options } => {
            let (opts, is_async) = convert_canonical_options(options);
            raw.op = "error-context.debug-message".to_string();
            raw.is_async = is_async;
            raw.options = opts;
        }
        CanonicalFunction::ErrorContextDrop => {
            raw.op = "error-context.drop".to_string();
        }
        CanonicalFunction::WaitableSetNew => {
            raw.op = "waitable-set.new".to_string();
        }
        CanonicalFunction::WaitableSetWait { memory } => {
            raw.op = "waitable-set.wait".to_string();
            raw.waitable_memory_index = Some(*memory);
        }
        CanonicalFunction::WaitableSetPoll { memory } => {
            raw.op = "waitable-set.poll".to_string();
            raw.waitable_memory_index = Some(*memory);
        }
        CanonicalFunction::WaitableSetDrop => {
            raw.op = "waitable-set.drop".to_string();
        }
        CanonicalFunction::WaitableJoin => {
            raw.op = "waitable.join".to_string();
        }
        CanonicalFunction::ThreadIndex => {
            raw.op = "thread.index".to_string();
        }
        CanonicalFunction::ThreadNewIndirect { func_ty_index, .. } => {
            raw.op = "thread.new-indirect".to_string();
            raw.type_index = Some(*func_ty_index);
        }
        CanonicalFunction::ThreadResumeLater => {
            raw.op = "thread.resume-later".to_string();
        }
        CanonicalFunction::ThreadSuspend => {
            raw.op = "thread.suspend".to_string();
        }
        CanonicalFunction::ThreadSuspendThenResume => {
            raw.op = "thread.suspend-then-resume".to_string();
        }
        CanonicalFunction::ThreadYieldThenResume => {
            raw.op = "thread.yield-then-resume".to_string();
        }
        CanonicalFunction::ThreadSuspendThenPromote => {
            raw.op = "thread.suspend-then-promote".to_string();
        }
        CanonicalFunction::ThreadYieldThenPromote => {
            raw.op = "thread.yield-then-promote".to_string();
        }
    }

    raw
}

fn checked_subrange(
    unchecked: Range<u64>,
    buf_len: usize,
    base_offset: usize,
) -> Result<(usize, usize), AbiError> {
    let start = usize::try_from(unchecked.start).map_err(|_| AbiError::UnexpectedEof {
        offset: base_offset,
        message: "section start offset overflow".to_string(),
    })?;
    let end = usize::try_from(unchecked.end).map_err(|_| AbiError::UnexpectedEof {
        offset: base_offset.saturating_add(start),
        message: "section end offset overflow".to_string(),
    })?;
    if start > end || end > buf_len {
        return Err(AbiError::UnexpectedEof {
            offset: base_offset.saturating_add(start),
            message: format!(
                "truncated embedded section: expected bytes {start}..{end}, available {buf_len}"
            ),
        });
    }
    Ok((start, end))
}

fn shift_error_offset(err: AbiError, base_offset: usize) -> AbiError {
    if base_offset == 0 {
        return err;
    }
    match err {
        AbiError::InvalidMagic { offset } => AbiError::InvalidMagic {
            offset: base_offset.saturating_add(offset),
        },
        AbiError::UnexpectedEof { offset, message } => AbiError::UnexpectedEof {
            offset: base_offset.saturating_add(offset),
            message,
        },
        AbiError::Malformed { offset, message } => AbiError::Malformed {
            offset: base_offset.saturating_add(offset),
            message,
        },
        AbiError::Io { path, source } => AbiError::Io { path, source },
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::parser::parse_bytes;

    fn analyze_wat(source: &str) -> ComponentNode {
        let bytes = wat::parse_str(source).expect("valid component WAT");
        let mut report = parse_bytes(&bytes).expect("parse component");
        let mut root = report.root_component.take().expect("root component");
        analyze_component(&bytes, &mut root).expect("wiring analysis");
        root
    }

    #[test]
    fn single_module_component_wiring() {
        let root = analyze_wat(
            r#"
            (component
              (core module $m
                (func (export "answer") (result i32) i32.const 42)
              )
              (core instance $inst (instantiate $m))
              (func (export "answer") (result s32)
                (canon lift (core func $inst "answer"))
              )
            )
            "#,
        );

        assert_eq!(root.wiring.core_instances.len(), 1);
        assert_eq!(root.wiring.core_instances[0].id, "core_inst[0]");
        assert!(!root.wiring.has_multi_instantiation);
        assert_eq!(root.wiring.module_instantiation_counts.get(&0), Some(&1));
        assert_eq!(root.exports.len(), 1);
        assert_eq!(root.exports[0].name, "answer");
        assert_eq!(
            root.exports[0].source_instance_id.as_deref(),
            Some("core_inst[0]")
        );
        assert_eq!(
            root.exports[0].source_module_path.as_deref(),
            Some("module[0]")
        );
    }

    #[test]
    fn two_module_composition_traces_from_exports_and_canonical_lower() {
        let root = analyze_wat(
            r#"
            (component
              (import "acme:demo/log" (instance $log
                (export "write" (func (param "msg" string)))
              ))
              (alias export $log "write" (func $log_write))

              (core module $provider
                (import "env" "log" (func $log (param i32 i32)))
                (memory (export "memory") 1)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                (func (export "helper") (param i32 i32)
                  local.get 0
                  local.get 1
                  call $log
                )
              )
              (core module $consumer
                (import "prov" "helper" (func $helper (param i32 i32)))
                (func (export "run")
                  i32.const 0
                  i32.const 0
                  call $helper
                )
              )
              (core module $mem_holder
                (memory (export "memory") 1)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
              )

              (core instance $mem_inst (instantiate $mem_holder))
              (core func $lower_log (canon lower (func $log_write)
                (memory (core memory $mem_inst "memory"))
                (realloc (core func $mem_inst "cabi_realloc"))
                string-encoding=utf8
              ))
              (core instance $prov_inst (instantiate $provider
                (with "env" (instance (export "log" (func $lower_log))))
              ))
              (core instance $cons_inst (instantiate $consumer
                (with "prov" (instance (export "helper" (func $prov_inst "helper"))))
              ))
              (func (export "run") (canon lift (core func $cons_inst "run")))
            )
            "#,
        );

        assert_eq!(root.imports.len(), 1);
        assert_eq!(root.imports[0].name, "acme:demo/log");
        assert_eq!(root.wiring.edges.len(), 2);

        // Edge 0: lower_log -> $provider (module[0])
        let e0 = &root.wiring.edges[0];
        assert_eq!(e0.id, "edge[0]");
        assert_eq!(e0.target_module_path, "module[0]");
        assert_eq!(e0.import_module, "env");
        assert_eq!(e0.import_name.as_deref(), Some("log"));
        match &e0.source {
            WiringSource::CanonicalOp {
                op_name,
                target_interface,
                target_item,
                ..
            } => {
                assert_eq!(op_name, "lower");
                assert_eq!(target_interface.as_deref(), Some("acme:demo/log"));
                assert_eq!(target_item.as_deref(), Some("write"));
            }
            other => panic!("expected CanonicalOp source, got {other:?}"),
        }

        // Edge 1: $provider::helper -> $consumer (module[1])
        let e1 = &root.wiring.edges[1];
        assert_eq!(e1.id, "edge[1]");
        assert_eq!(e1.target_module_path, "module[1]");
        assert_eq!(e1.import_module, "prov");
        assert_eq!(e1.import_name.as_deref(), Some("helper"));
        match &e1.source {
            WiringSource::CoreModuleExport {
                module_index,
                module_path,
                export_name,
                ..
            } => {
                assert_eq!(*module_index, 0);
                assert_eq!(module_path, "module[0]");
                assert_eq!(export_name, "helper");
            }
            other => panic!("expected CoreModuleExport source, got {other:?}"),
        }
    }

    #[test]
    fn multi_instantiation_and_nested_component_wiring() {
        let root = analyze_wat(
            r#"
            (component
              (core module $worker
                (func (export "id") (result i32) i32.const 7)
              )
              (core instance $w1 (instantiate $worker))
              (core instance $w2 (instantiate $worker))

              (component $nested
                (core module $inner
                  (func (export "answer") (result i32) i32.const 42)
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
        );

        assert!(root.wiring.has_multi_instantiation);
        assert_eq!(root.wiring.module_instantiation_counts.get(&0), Some(&2));
        assert_eq!(root.wiring.core_instances.len(), 2);
        assert_ne!(
            root.wiring.core_instances[0].id,
            root.wiring.core_instances[1].id
        );

        assert_eq!(root.exports.len(), 3);
        let first = root
            .exports
            .iter()
            .find(|e| e.name == "first")
            .expect("first export");
        let second = root
            .exports
            .iter()
            .find(|e| e.name == "second")
            .expect("second export");
        let nested_exp = root
            .exports
            .iter()
            .find(|e| e.name == "nested")
            .expect("nested export");

        assert_eq!(first.source_instance_id.as_deref(), Some("core_inst[0]"));
        assert_eq!(second.source_instance_id.as_deref(), Some("core_inst[1]"));
        assert_eq!(
            nested_exp.source_module_path.as_deref(),
            Some("component[0]/module[0]")
        );

        // Nested component has its own scoped IDs.
        let nested = &root.nested_components[0];
        assert_eq!(nested.wiring.core_instances.len(), 1);
        assert_eq!(
            nested.wiring.core_instances[0].id,
            "component[0]/core_inst[0]"
        );
        assert_eq!(nested.exports.len(), 1);
        assert_eq!(nested.exports[0].name, "answer");
        assert_eq!(
            nested.exports[0].source_module_path.as_deref(),
            Some("component[0]/module[0]")
        );
    }

    #[test]
    fn wac_plug_composed_fixture_wiring() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../.tmp/fixtures/12-component-wac-composed/component.wasm");
        if !fixture.exists() {
            return;
        }
        let bytes = std::fs::read(&fixture).expect("read fixture 12");
        let mut report = parse_bytes(&bytes).expect("parse fixture 12");
        let mut root = report.root_component.take().expect("root component");
        analyze_component(&bytes, &mut root).expect("wiring analysis");

        assert_eq!(root.nested_components.len(), 2);
        assert_eq!(root.exports.len(), 1);
        assert_eq!(root.exports[0].name, "acme:app/run@0.1.0");
        assert_eq!(
            root.exports[0].source_module_path.as_deref(),
            Some("component[1]/module[0]")
        );

        // component[1] wires acme:math/ops@0.1.0::add via canon lower into component[1]/module[0].
        let socket = &root.nested_components[1];
        assert_eq!(socket.wiring.edges.len(), 1);
        assert_eq!(
            socket.wiring.edges[0].target_module_path,
            "component[1]/module[0]"
        );
        match &socket.wiring.edges[0].source {
            WiringSource::CanonicalOp {
                op_name,
                target_interface,
                target_item,
                ..
            } => {
                assert_eq!(op_name, "lower");
                assert_eq!(target_interface.as_deref(), Some("acme:math/ops@0.1.0"));
                assert_eq!(target_item.as_deref(), Some("add"));
            }
            other => panic!("expected CanonicalOp, got {other:?}"),
        }
    }
}
