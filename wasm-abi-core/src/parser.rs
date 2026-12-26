use std::ops::Range;

use wasmparser::{Chunk, Encoding, Parser, Payload};

use crate::core_section::{parse_core_module, parse_producers_section};
use crate::error::AbiError;
use crate::features::parse_target_features_section;
use crate::model::{AnalysisReport, ComponentNode, SectionInfo};

const WASM_MAGIC: &[u8; 4] = b"\0asm";

/// Parses raw WebAssembly bytes (Core module or Component) into a structural `AnalysisReport`
/// without panicking on empty, bad-magic, truncated, or malformed inputs (Issue #5).
pub fn parse_bytes(bytes: &[u8]) -> Result<AnalysisReport, AbiError> {
    validate_magic_prefix(bytes, 0)?;

    let mut parser = Parser::new(0);
    let encoding = match parser
        .parse(bytes, true)
        .map_err(AbiError::from_wasmparser)?
    {
        Chunk::Parsed {
            payload: Payload::Version { encoding, .. },
            ..
        } => encoding,
        Chunk::Parsed { .. } => {
            return Err(AbiError::Malformed {
                offset: 0,
                message: "expected WebAssembly version header".to_string(),
            });
        }
        Chunk::NeedMoreData(_) => {
            return Err(AbiError::UnexpectedEof {
                offset: bytes.len(),
                message: "truncated WebAssembly header".to_string(),
            });
        }
    };

    match encoding {
        Encoding::Module => {
            let core = parse_core_module(bytes, "module[0]".to_string(), 0, 0, bytes.len())?;
            Ok(AnalysisReport::from_core_module(bytes.len(), core))
        }
        Encoding::Component => {
            let root = parse_component(bytes, 0..bytes.len(), "root".to_string(), 0)?;
            Ok(AnalysisReport::from_component(bytes.len(), root))
        }
    }
}

fn validate_magic_prefix(bytes: &[u8], base_offset: usize) -> Result<(), AbiError> {
    if bytes.is_empty() {
        return Err(AbiError::UnexpectedEof {
            offset: base_offset,
            message: "empty input".to_string(),
        });
    }
    let check_len = bytes.len().min(WASM_MAGIC.len());
    if bytes[..check_len] != WASM_MAGIC[..check_len] {
        return Err(AbiError::InvalidMagic {
            offset: base_offset,
        });
    }
    if bytes.len() < 8 {
        return Err(AbiError::UnexpectedEof {
            offset: base_offset.saturating_add(bytes.len()),
            message: "truncated WebAssembly header".to_string(),
        });
    }
    Ok(())
}

fn parse_component(
    full_bytes: &[u8],
    range: Range<usize>,
    path: String,
    index: u32,
) -> Result<ComponentNode, AbiError> {
    if range.start > range.end || range.end > full_bytes.len() {
        return Err(AbiError::UnexpectedEof {
            offset: range.start,
            message: "component byte range exceeds input length".to_string(),
        });
    }

    let comp_bytes = &full_bytes[range.start..range.end];
    validate_magic_prefix(comp_bytes, range.start)?;

    let mut node = ComponentNode {
        path: path.clone(),
        index,
        offset: range.start,
        byte_size: comp_bytes.len(),
        ..Default::default()
    };

    let mut parser = Parser::new(0);
    let mut pos: usize = 0;
    let mut core_module_index: u32 = 0;
    let mut nested_component_index: u32 = 0;

    loop {
        let remaining = &comp_bytes[pos..];
        let chunk = parser
            .parse(remaining, true)
            .map_err(|err| shift_error_offset(AbiError::from_wasmparser(err), range.start))?;

        let (consumed, payload) = match chunk {
            Chunk::Parsed { consumed, payload } => (consumed, payload),
            Chunk::NeedMoreData(_) => {
                return Err(AbiError::UnexpectedEof {
                    offset: range.start.saturating_add(pos),
                    message: "unexpected end of component binary".to_string(),
                });
            }
        };

        match payload {
            Payload::Version { encoding, .. } => {
                if encoding != Encoding::Component {
                    return Err(AbiError::Malformed {
                        offset: range.start.saturating_add(pos),
                        message: "expected WebAssembly Component encoding".to_string(),
                    });
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ModuleSection {
                unchecked_range, ..
            } => {
                let (u_start, u_end) =
                    checked_subrange(unchecked_range, comp_bytes.len(), range.start)?;
                let abs_start = range.start.saturating_add(u_start);
                let size = u_end.saturating_sub(u_start);
                node.sections.push(SectionInfo {
                    name: "core-module".to_string(),
                    offset: abs_start,
                    byte_size: size,
                });

                let mod_path = child_path(&path, "module", core_module_index);
                let core_mod = parse_core_module(
                    &comp_bytes[u_start..u_end],
                    mod_path,
                    core_module_index,
                    abs_start,
                    size,
                )?;
                node.core_modules.push(core_mod);
                core_module_index = core_module_index.saturating_add(1);
                pos = u_end;
            }
            Payload::ComponentSection {
                unchecked_range, ..
            } => {
                let (u_start, u_end) =
                    checked_subrange(unchecked_range, comp_bytes.len(), range.start)?;
                let abs_start = range.start.saturating_add(u_start);
                let abs_end = range.start.saturating_add(u_end);
                let size = u_end.saturating_sub(u_start);
                node.sections.push(SectionInfo {
                    name: "component".to_string(),
                    offset: abs_start,
                    byte_size: size,
                });

                let nested_path = child_path(&path, "component", nested_component_index);
                let nested = parse_component(
                    full_bytes,
                    abs_start..abs_end,
                    nested_path,
                    nested_component_index,
                )?;
                node.nested_components.push(nested);
                nested_component_index = nested_component_index.saturating_add(1);
                pos = u_end;
            }
            Payload::InstanceSection(reader) => {
                record_component_section(&mut node, "core-instance", reader.range(), range.start);
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::CoreTypeSection(reader) => {
                record_component_section(&mut node, "core-type", reader.range(), range.start);
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentInstanceSection(reader) => {
                record_component_section(&mut node, "instance", reader.range(), range.start);
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentAliasSection(reader) => {
                record_component_section(&mut node, "alias", reader.range(), range.start);
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentTypeSection(reader) => {
                record_component_section(&mut node, "component-type", reader.range(), range.start);
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentCanonicalSection(reader) => {
                record_component_section(&mut node, "canon", reader.range(), range.start);
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentStartSection { range: r, .. } => {
                record_component_section(&mut node, "component-start", r, range.start);
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentImportSection(reader) => {
                record_component_section(
                    &mut node,
                    "component-import",
                    reader.range(),
                    range.start,
                );
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::ComponentExportSection(reader) => {
                record_component_section(
                    &mut node,
                    "component-export",
                    reader.range(),
                    range.start,
                );
                for item in reader {
                    let _ = item.map_err(|e| {
                        shift_error_offset(AbiError::from_wasmparser(e), range.start)
                    })?;
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::CustomSection(reader) => {
                let name = format!("custom:{}", reader.name());
                record_component_section(&mut node, &name, reader.range(), range.start);
                match reader.name() {
                    "producers" => {
                        parse_producers_section(reader.data(), &mut node.producers);
                    }
                    "target_features" => {
                        parse_target_features_section(
                            reader.data(),
                            &mut node.declared_target_features,
                        );
                    }
                    _ => {}
                }
                pos = pos.saturating_add(consumed);
            }
            Payload::UnknownSection { id, range: r, .. } => {
                record_component_section(&mut node, &format!("unknown:{id}"), r, range.start);
                pos = pos.saturating_add(consumed);
            }
            Payload::End(_) => break,
            _ => {
                pos = pos.saturating_add(consumed);
            }
        }
    }

    Ok(node)
}

fn child_path(parent: &str, kind: &str, index: u32) -> String {
    if parent == "root" || parent.is_empty() {
        format!("{kind}[{index}]")
    } else {
        format!("{parent}/{kind}[{index}]")
    }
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

fn record_component_section(
    node: &mut ComponentNode,
    name: &str,
    range: Range<u64>,
    base_offset: usize,
) {
    let start = usize::try_from(range.start).unwrap_or(0);
    let end = usize::try_from(range.end).unwrap_or(start);
    node.sections.push(SectionInfo {
        name: name.to_string(),
        offset: base_offset.saturating_add(start),
        byte_size: end.saturating_sub(start),
    });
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
    use super::*;
    use crate::error::ParseErrorKind;
    use crate::model::InputKind;
    use crate::test_helpers;

    #[test]
    fn detects_core_module_transparently() {
        let bytes = test_helpers::build_single_core_module();
        let report = parse_bytes(&bytes).expect("parse core module");
        assert_eq!(report.input_kind, InputKind::CoreModule);
        assert_eq!(report.summary.core_module_count, 1);
        assert_eq!(report.summary.nested_component_count, 0);
        let core = report.core_module.expect("core module present");
        assert_eq!(core.path, "module[0]");
        assert_eq!(core.offset, 0);
        assert_eq!(core.byte_size, bytes.len());
    }

    #[test]
    fn parses_multi_module_and_nested_component_with_stable_paths() {
        let bytes = test_helpers::build_nested_component();
        let report = parse_bytes(&bytes).expect("parse nested component");
        assert_eq!(report.input_kind, InputKind::Component);
        assert_eq!(report.summary.core_module_count, 2);
        assert_eq!(report.summary.nested_component_count, 1);

        let root = report.root_component.expect("root component");
        assert_eq!(root.path, "root");
        assert_eq!(root.core_modules.len(), 1);
        assert_eq!(root.core_modules[0].path, "module[0]");
        assert_eq!(root.nested_components.len(), 1);
        assert_eq!(root.nested_components[0].path, "component[0]");
        assert_eq!(root.nested_components[0].core_modules.len(), 1);
        assert_eq!(
            root.nested_components[0].core_modules[0].path,
            "component[0]/module[0]"
        );

        // Verify byte ranges slice back cleanly to valid Wasm headers
        let m0 = &root.core_modules[0];
        assert_eq!(&bytes[m0.offset..m0.offset + 4], b"\0asm");
        let nc = &root.nested_components[0];
        assert_eq!(&bytes[nc.offset..nc.offset + 4], b"\0asm");
        let inner = &nc.core_modules[0];
        assert_eq!(&bytes[inner.offset..inner.offset + 4], b"\0asm");
    }

    #[test]
    fn rejects_empty_bad_magic_truncated_and_corrupt_without_panicking() {
        // Empty
        let err = parse_bytes(&[]).expect_err("empty must fail");
        assert_eq!(err.parse_error_kind(), Some(ParseErrorKind::UnexpectedEof));

        // Bad magic
        let err = parse_bytes(b"not a wasm file at all").expect_err("bad magic must fail");
        assert_eq!(err.parse_error_kind(), Some(ParseErrorKind::InvalidMagic));

        // Short bad magic
        let err = parse_bytes(b"hi").expect_err("short bad magic must fail");
        assert_eq!(err.parse_error_kind(), Some(ParseErrorKind::InvalidMagic));

        // Partial magic prefix (truncated)
        let err = parse_bytes(b"\0as").expect_err("partial magic must fail");
        assert_eq!(err.parse_error_kind(), Some(ParseErrorKind::UnexpectedEof));

        // Truncated component at 40 bytes
        let comp = test_helpers::build_nested_component();
        let truncated = &comp[..comp.len().min(40)];
        let err = parse_bytes(truncated).expect_err("truncated component must fail");
        assert_eq!(err.parse_error_kind(), Some(ParseErrorKind::UnexpectedEof));

        // Truncated at every single byte prefix must never panic
        for len in 0..comp.len() {
            let _ = parse_bytes(&comp[..len]);
        }

        // Corrupt version header
        let err = parse_bytes(b"\0asm\xff\xff\xff\xff").expect_err("bad version must fail");
        assert!(err.parse_error_kind().is_some());
    }
}
