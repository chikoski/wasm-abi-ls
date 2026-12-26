use wasmparser::{
    CompositeInnerType, ExternalKind, KnownCustom, MemoryType, Name, Parser, Payload, TableType,
    TypeRef,
};

use crate::error::AbiError;
use crate::features::{FeatureObserver, parse_target_features_section};
use crate::model::{
    CoreExport, CoreImport, CoreModuleInfo, CoreTypeDef, CoreTypeKind, EntityKind, EntitySignature,
    FuncSignature, GlobalSignature, MemorySignature, ProducerEntry, ProducersField, SectionInfo,
    TableSignature, TagSignature, format_func_sig,
};

/// Parses a single Core WebAssembly module binary slice into `CoreModuleInfo` (Issue #6).
pub fn parse_core_module(
    bytes: &[u8],
    path: String,
    index: u32,
    base_offset: usize,
    byte_size: usize,
) -> Result<CoreModuleInfo, AbiError> {
    let mut info = CoreModuleInfo {
        path,
        index,
        offset: base_offset,
        byte_size,
        ..Default::default()
    };

    let mut func_type_indices: Vec<u32> = Vec::new();
    let mut tag_type_indices: Vec<u32> = Vec::new();
    let mut raw_exports: Vec<(String, EntityKind, u32)> = Vec::new();
    let mut type_index: u32 = 0;
    let mut rec_group_counter: u32 = 0;
    let mut saw_version = false;
    let mut feature_observer = FeatureObserver::new();

    for payload_res in Parser::new(0).parse_all(bytes) {
        let payload = payload_res.map_err(AbiError::from_wasmparser)?;
        match payload {
            Payload::Version { encoding, .. } => {
                if encoding != wasmparser::Encoding::Module {
                    return Err(AbiError::Malformed {
                        offset: base_offset,
                        message: "expected Core Wasm module encoding".to_string(),
                    });
                }
                saw_version = true;
            }
            Payload::TypeSection(reader) => {
                record_section(&mut info, "type", reader.range(), base_offset);
                for rec_group_res in reader {
                    let rec_group = rec_group_res.map_err(AbiError::from_wasmparser)?;
                    let is_explicit = rec_group.is_explicit_rec_group();
                    let sub_types: Vec<_> = rec_group.into_types().collect();
                    let in_rec_group = is_explicit || sub_types.len() > 1;
                    feature_observer.observe_rec_group(in_rec_group, &sub_types);
                    let rg_idx = if in_rec_group {
                        info.has_rec_group = true;
                        let id = rec_group_counter;
                        rec_group_counter += 1;
                        Some(id)
                    } else {
                        None
                    };

                    for sub_ty in sub_types {
                        let (kind, display) = match &sub_ty.composite_type.inner {
                            CompositeInnerType::Func(func_ty) => {
                                let params: Vec<String> =
                                    func_ty.params().iter().map(ToString::to_string).collect();
                                let results: Vec<String> =
                                    func_ty.results().iter().map(ToString::to_string).collect();
                                let display = format_func_sig(&params, &results);
                                (CoreTypeKind::Func { params, results }, display)
                            }
                            CompositeInnerType::Struct(st) => {
                                let detail = st.to_string();
                                let display = format!("struct {detail}");
                                (
                                    CoreTypeKind::Struct {
                                        field_count: st.fields.len(),
                                        detail,
                                    },
                                    display,
                                )
                            }
                            CompositeInnerType::Array(arr) => {
                                let detail = arr.to_string();
                                let display = format!("array {detail}");
                                (CoreTypeKind::Array { detail }, display)
                            }
                            CompositeInnerType::Cont(cont) => {
                                let detail = cont.to_string();
                                let display = format!("cont {detail}");
                                (CoreTypeKind::Cont { detail }, display)
                            }
                        };
                        info.types.push(CoreTypeDef {
                            index: type_index,
                            rec_group_index: rg_idx,
                            kind,
                            display,
                        });
                        type_index = type_index.saturating_add(1);
                    }
                }
            }
            Payload::ImportSection(reader) => {
                record_section(&mut info, "import", reader.range(), base_offset);
                for import_res in reader.into_imports() {
                    let import = import_res.map_err(AbiError::from_wasmparser)?;
                    let (kind, entity_index, signature) = match import.ty {
                        TypeRef::Func(ty_idx) | TypeRef::FuncExact(ty_idx) => {
                            let idx = func_type_indices.len() as u32;
                            func_type_indices.push(ty_idx);
                            let sig = resolve_func_sig(&info.types, ty_idx);
                            (EntityKind::Func, idx, EntitySignature::Func(sig))
                        }
                        TypeRef::Table(tt) => {
                            let idx = info.tables.len() as u32;
                            feature_observer.observe_table_type(tt);
                            let sig = table_sig_from(tt);
                            info.tables.push(sig.clone());
                            (EntityKind::Table, idx, EntitySignature::Table(sig))
                        }
                        TypeRef::Memory(mt) => {
                            let idx = info.memories.len() as u32;
                            feature_observer.observe_memory_type(mt);
                            let sig = memory_sig_from(mt);
                            info.memories.push(sig.clone());
                            (EntityKind::Memory, idx, EntitySignature::Memory(sig))
                        }
                        TypeRef::Global(gt) => {
                            let idx = info.globals.len() as u32;
                            feature_observer.observe_global_type(gt, true);
                            let sig = GlobalSignature {
                                value_type: gt.content_type.to_string(),
                                mutable: gt.mutable,
                                shared: gt.shared,
                            };
                            info.globals.push(sig.clone());
                            (EntityKind::Global, idx, EntitySignature::Global(sig))
                        }
                        TypeRef::Tag(tag_ty) => {
                            let idx = tag_type_indices.len() as u32;
                            feature_observer.observe_tag();
                            tag_type_indices.push(tag_ty.func_type_idx);
                            let sig = resolve_tag_sig(&info.types, tag_ty.func_type_idx);
                            (EntityKind::Tag, idx, EntitySignature::Tag(sig))
                        }
                    };

                    info.imports.push(CoreImport {
                        module: import.module.to_string(),
                        name: import.name.to_string(),
                        kind,
                        index: entity_index,
                        signature,
                    });
                }
            }
            Payload::FunctionSection(reader) => {
                record_section(&mut info, "function", reader.range(), base_offset);
                for ty_idx_res in reader {
                    let ty_idx = ty_idx_res.map_err(AbiError::from_wasmparser)?;
                    func_type_indices.push(ty_idx);
                    info.defined_function_count = info.defined_function_count.saturating_add(1);
                }
            }
            Payload::TableSection(reader) => {
                record_section(&mut info, "table", reader.range(), base_offset);
                for table_res in reader {
                    let table = table_res.map_err(AbiError::from_wasmparser)?;
                    feature_observer.observe_table(&table);
                    info.tables.push(table_sig_from(table.ty));
                }
            }
            Payload::MemorySection(reader) => {
                record_section(&mut info, "memory", reader.range(), base_offset);
                for mem_res in reader {
                    let mem = mem_res.map_err(AbiError::from_wasmparser)?;
                    feature_observer.observe_memory_type(mem);
                    info.memories.push(memory_sig_from(mem));
                }
            }
            Payload::GlobalSection(reader) => {
                record_section(&mut info, "global", reader.range(), base_offset);
                for global_res in reader {
                    let global = global_res.map_err(AbiError::from_wasmparser)?;
                    feature_observer.observe_global_type(global.ty, false);
                    feature_observer.observe_const_expr(&global.init_expr);
                    info.globals.push(GlobalSignature {
                        value_type: global.ty.content_type.to_string(),
                        mutable: global.ty.mutable,
                        shared: global.ty.shared,
                    });
                }
            }
            Payload::TagSection(reader) => {
                record_section(&mut info, "tag", reader.range(), base_offset);
                for tag_res in reader {
                    let tag = tag_res.map_err(AbiError::from_wasmparser)?;
                    feature_observer.observe_tag();
                    tag_type_indices.push(tag.func_type_idx);
                }
            }
            Payload::ExportSection(reader) => {
                record_section(&mut info, "export", reader.range(), base_offset);
                for export_res in reader {
                    let export = export_res.map_err(AbiError::from_wasmparser)?;
                    let kind = match export.kind {
                        ExternalKind::Func | ExternalKind::FuncExact => EntityKind::Func,
                        ExternalKind::Table => EntityKind::Table,
                        ExternalKind::Memory => EntityKind::Memory,
                        ExternalKind::Global => EntityKind::Global,
                        ExternalKind::Tag => EntityKind::Tag,
                    };
                    raw_exports.push((export.name.to_string(), kind, export.index));
                }
            }
            Payload::StartSection { func, range } => {
                record_section(&mut info, "start", range, base_offset);
                info.has_start_section = true;
                info.start_function = Some(func);
            }
            Payload::ElementSection(reader) => {
                record_section(&mut info, "element", reader.range(), base_offset);
                for elem_res in reader {
                    let elem = elem_res.map_err(AbiError::from_wasmparser)?;
                    feature_observer.observe_element(&elem);
                }
            }
            Payload::DataCountSection { range, .. } => {
                record_section(&mut info, "data-count", range, base_offset);
                feature_observer.observe_data_count_section();
            }
            Payload::DataSection(reader) => {
                record_section(&mut info, "data", reader.range(), base_offset);
                for data_res in reader {
                    let data = data_res.map_err(AbiError::from_wasmparser)?;
                    feature_observer.observe_data(&data);
                }
            }
            Payload::CodeSectionStart {
                unchecked_range, ..
            } => {
                let end = usize::try_from(unchecked_range.end).unwrap_or(usize::MAX);
                if end > bytes.len() {
                    let start = usize::try_from(unchecked_range.start).unwrap_or(0);
                    return Err(AbiError::UnexpectedEof {
                        offset: base_offset.saturating_add(start),
                        message: "truncated code section".to_string(),
                    });
                }
                record_section(&mut info, "code", unchecked_range, base_offset);
            }
            Payload::CodeSectionEntry(body) => {
                let locals = body
                    .get_locals_reader()
                    .map_err(AbiError::from_wasmparser)?;
                for local_res in locals {
                    let (_count, val_ty) = local_res.map_err(AbiError::from_wasmparser)?;
                    feature_observer.observe_val_type(val_ty);
                }
                feature_observer.observe_function_operators(&body);
            }
            Payload::CustomSection(reader) => {
                let sec_name = format!("custom:{}", reader.name());
                record_section(&mut info, &sec_name, reader.range(), base_offset);
                match reader.name() {
                    "producers" => {
                        parse_producers_section(reader.data(), &mut info.producers);
                    }
                    "target_features" => {
                        parse_target_features_section(
                            reader.data(),
                            &mut info.declared_target_features,
                        );
                    }
                    _ => {
                        if let KnownCustom::Name(name_reader) = reader.as_known() {
                            info.has_name_section = true;
                            parse_name_section(name_reader, &mut info);
                        }
                    }
                }
            }
            Payload::UnknownSection { id, range, .. } => {
                record_section(&mut info, &format!("unknown:{id}"), range, base_offset);
            }
            Payload::End(_) => break,
            _ => {}
        }
    }

    if !saw_version {
        return Err(AbiError::UnexpectedEof {
            offset: base_offset,
            message: "empty or incomplete Core Wasm module".to_string(),
        });
    }

    // Resolve export typed signatures across all 5 entity kinds after all index spaces are complete.
    for (name, kind, idx) in raw_exports {
        let signature = match kind {
            EntityKind::Func => func_type_indices
                .get(idx as usize)
                .map(|&ty_idx| EntitySignature::Func(resolve_func_sig(&info.types, ty_idx))),
            EntityKind::Table => info
                .tables
                .get(idx as usize)
                .cloned()
                .map(EntitySignature::Table),
            EntityKind::Memory => info
                .memories
                .get(idx as usize)
                .cloned()
                .map(EntitySignature::Memory),
            EntityKind::Global => info
                .globals
                .get(idx as usize)
                .cloned()
                .map(EntitySignature::Global),
            EntityKind::Tag => tag_type_indices
                .get(idx as usize)
                .map(|&ty_idx| EntitySignature::Tag(resolve_tag_sig(&info.types, ty_idx))),
        };
        info.exports.push(CoreExport {
            name,
            kind,
            index: idx,
            signature,
        });
    }

    info.has_shared_memory = info.memories.iter().any(|m| m.shared);
    info.has_memory64 = info.memories.iter().any(|m| m.memory64);
    info.has_multi_memory = info.memories.len() > 1;

    feature_observer.observe_module_summary(&info);
    info.observed_features = feature_observer.into_sorted_vec();

    Ok(info)
}

fn record_section(
    info: &mut CoreModuleInfo,
    name: &str,
    range: std::ops::Range<u64>,
    base_offset: usize,
) {
    let start = usize::try_from(range.start).unwrap_or(0);
    let end = usize::try_from(range.end).unwrap_or(start);
    info.sections.push(SectionInfo {
        name: name.to_string(),
        offset: base_offset.saturating_add(start),
        byte_size: end.saturating_sub(start),
    });
}

fn table_sig_from(tt: TableType) -> TableSignature {
    TableSignature {
        element_type: tt.element_type.to_string(),
        initial: tt.initial,
        maximum: tt.maximum,
        table64: tt.table64,
        shared: tt.shared,
    }
}

fn memory_sig_from(mt: MemoryType) -> MemorySignature {
    MemorySignature {
        initial: mt.initial,
        maximum: mt.maximum,
        memory64: mt.memory64,
        shared: mt.shared,
        page_size_log2: mt.page_size_log2,
    }
}

fn resolve_func_sig(types: &[CoreTypeDef], type_index: u32) -> FuncSignature {
    if let Some(CoreTypeDef {
        kind: CoreTypeKind::Func { params, results },
        ..
    }) = types.get(type_index as usize)
    {
        FuncSignature {
            type_index,
            params: params.clone(),
            results: results.clone(),
        }
    } else {
        FuncSignature {
            type_index,
            params: Vec::new(),
            results: Vec::new(),
        }
    }
}

fn resolve_tag_sig(types: &[CoreTypeDef], type_index: u32) -> TagSignature {
    let f = resolve_func_sig(types, type_index);
    TagSignature {
        type_index,
        params: f.params,
        results: f.results,
    }
}

fn parse_name_section(reader: wasmparser::NameSectionReader<'_>, info: &mut CoreModuleInfo) {
    for name_res in reader {
        let Ok(name) = name_res else {
            break;
        };
        match name {
            Name::Module { name, .. } => {
                info.name = Some(name.to_string());
            }
            Name::Function(func_map) => {
                for naming_res in func_map {
                    let Ok(naming) = naming_res else {
                        break;
                    };
                    info.function_names
                        .insert(naming.index, naming.name.to_string());
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn parse_producers_section(data: &[u8], out: &mut Vec<ProducersField>) {
    let mut reader = wasmparser::BinaryReader::new(data, 0);
    let Ok(field_count) = reader.read_var_u32() else {
        return;
    };
    for _ in 0..field_count {
        if reader.eof() {
            break;
        }
        let Ok(field_name) = reader.read_unlimited_string() else {
            break;
        };
        let Ok(value_count) = reader.read_var_u32() else {
            break;
        };
        let mut entries = Vec::new();
        for _ in 0..value_count {
            if reader.eof() {
                break;
            }
            let Ok(name) = reader.read_unlimited_string() else {
                break;
            };
            let Ok(version) = reader.read_unlimited_string() else {
                break;
            };
            entries.push(ProducerEntry {
                name: name.to_string(),
                version: version.to_string(),
            });
        }
        if field_name.is_empty() {
            continue;
        }
        if !entries.is_empty() || value_count == 0 {
            out.push(ProducersField {
                field: field_name.to_string(),
                entries,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EntitySignature;

    #[test]
    fn parses_all_five_entity_kinds_rec_group_and_name_section() {
        let wasm = wat::parse_str(
            r#"
            (module $all_entities
              (rec
                (type $pair_fn (func (param i32 i64) (result i32 i64)))
                (type $exn_fn (func (param i32)))
              )
              (type $single_fn (func (param funcref) (result externref)))

              (import "ext" "add_pair" (func $imp_pair (type $pair_fn)))
              (import "ext" "tbl" (table $imp_tbl 1 4 funcref))
              (import "ext" "mem" (memory $imp_mem 1 8))
              (import "ext" "g_imm" (global $imp_g_imm i32))
              (import "ext" "g_mut" (global $imp_g_mut (mut i64)))
              (import "ext" "err_tag" (tag $imp_tag (type $exn_fn)))

              (table $exp_tbl 2 4 funcref)
              (memory $exp_mem 1 4)
              (global $exp_g_imm i32 (i32.const 42))
              (global $exp_g_mut (mut f32) (f32.const 1.5))
              (tag $exp_tag (type $exn_fn))

              (func $compute_pair (export "compute_pair") (type $pair_fn)
                local.get 0
                local.get 1
                call $imp_pair
              )
              (func $echo_ref (export "echo_ref") (type $single_fn)
                ref.null extern
              )

              (export "tbl" (table $exp_tbl))
              (export "mem" (memory $exp_mem))
              (export "g_imm" (global $exp_g_imm))
              (export "g_mut" (global $exp_g_mut))
              (export "err_tag" (tag $exp_tag))
            )
            "#,
        )
        .expect("valid wat");

        let info = parse_core_module(&wasm, "module[0]".to_string(), 0, 0, wasm.len())
            .expect("parse succeeds");

        assert!(info.has_rec_group);
        assert!(info.has_name_section);
        assert_eq!(info.name.as_deref(), Some("all_entities"));
        assert!(info.function_names.values().any(|v| v == "compute_pair"));
        assert!(info.function_names.values().any(|v| v == "echo_ref"));
        assert_eq!(info.imports.len(), 6);
        assert_eq!(info.exports.len(), 7);
        assert!(info.has_multi_memory);
        assert!(!info.has_memory64);
        assert!(!info.has_shared_memory);

        // Verify multivalue function export signature
        let compute_pair = info
            .exports
            .iter()
            .find(|e| e.name == "compute_pair")
            .expect("compute_pair export");
        assert_eq!(
            compute_pair.signature,
            Some(EntitySignature::Func(FuncSignature {
                type_index: 0,
                params: vec!["i32".into(), "i64".into()],
                results: vec!["i32".into(), "i64".into()],
            }))
        );

        // Verify reference types signature
        let echo_ref = info
            .exports
            .iter()
            .find(|e| e.name == "echo_ref")
            .expect("echo_ref export");
        assert_eq!(
            echo_ref.signature,
            Some(EntitySignature::Func(FuncSignature {
                type_index: 2,
                params: vec!["funcref".into()],
                results: vec!["externref".into()],
            }))
        );

        // Verify tag export signature
        let err_tag = info
            .exports
            .iter()
            .find(|e| e.name == "err_tag")
            .expect("err_tag export");
        assert_eq!(err_tag.kind, EntityKind::Tag);
        assert_eq!(
            err_tag.signature,
            Some(EntitySignature::Tag(TagSignature {
                type_index: 1,
                params: vec!["i32".into()],
                results: vec![],
            }))
        );
    }

    #[test]
    fn parses_memory64_shared_and_start_section() {
        let wasm = wat::parse_str(
            r#"
            (module
              (memory $m64 i64 1 4)
              (memory $mshared 1 2 shared)
              (func $init)
              (start $init)
              (export "m64" (memory $m64))
              (export "mshared" (memory $mshared))
            )
            "#,
        )
        .expect("valid wat");

        let info = parse_core_module(&wasm, "module[0]".to_string(), 0, 0, wasm.len())
            .expect("parse succeeds");

        assert!(info.has_memory64);
        assert!(info.has_shared_memory);
        assert!(info.has_multi_memory);
        assert!(info.has_start_section);
        assert_eq!(info.start_function, Some(0));
    }

    #[test]
    fn parses_producers_custom_section() {
        let mut module = wasm_encoder::Module::new();
        let mut producers = wasm_encoder::ProducersSection::new();
        let mut field = wasm_encoder::ProducersField::new();
        field.value("wit-component:adapter", "0.1.0");
        producers.field("processed-by", &field);
        module.section(&producers);
        let bytes = module.finish();

        let info = parse_core_module(&bytes, "module[0]".to_string(), 0, 0, bytes.len())
            .expect("parse succeeds");

        assert_eq!(info.producers.len(), 1);
        assert_eq!(info.producers[0].field, "processed-by");
        assert_eq!(info.producers[0].entries.len(), 1);
        assert_eq!(info.producers[0].entries[0].name, "wit-component:adapter");
        assert_eq!(info.producers[0].entries[0].version, "0.1.0");
    }

    #[test]
    fn parses_gc_struct_array_and_handles_corrupt_name_section_safely() {
        let wasm = wat::parse_str(
            r#"
            (module
              (rec
                (type $node (struct (field i32) (field (mut (ref null $node)))))
                (type $arr (array (mut i32)))
              )
              (func (export "noop"))
            )
            "#,
        )
        .expect("valid GC wat");

        let info = parse_core_module(&wasm, "module[0]".to_string(), 0, 0, wasm.len())
            .expect("parse GC module");
        assert!(info.has_rec_group);
        assert!(
            info.types
                .iter()
                .any(|t| matches!(t.kind, CoreTypeKind::Struct { field_count: 2, .. }))
        );
        assert!(
            info.types
                .iter()
                .any(|t| matches!(t.kind, CoreTypeKind::Array { .. }))
        );

        // Append a corrupt `name` custom section and confirm parsing does not panic.
        let mut mod_enc = wasm_encoder::Module::new();
        mod_enc.section(&wasm_encoder::CustomSection {
            name: std::borrow::Cow::Borrowed("name"),
            data: std::borrow::Cow::Borrowed(&[0xff, 0xff, 0xff]),
        });
        let corrupt_name_bytes = mod_enc.finish();
        let info2 = parse_core_module(
            &corrupt_name_bytes,
            "module[0]".to_string(),
            0,
            0,
            corrupt_name_bytes.len(),
        )
        .expect("corrupt name custom section must not fail or panic");
        assert!(info2.has_name_section);
    }
}
