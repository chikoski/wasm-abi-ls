use std::collections::{BTreeMap, BTreeSet};

use crate::error::AbiError;
use crate::model::{
    CanonicalOpInfo, CanonicalOptions, ComponentNode, StringEncoding, WiringSource,
};
use crate::wiring::{ComponentScope, RawCanonicalOp, RawCanonicalOptionKind, scan_component_scope};

/// Analyzes Canonical ABI operations (`lift`, `lower`, `resource.*`, async ops) and options (Issue #10).
///
/// `full_bytes` is the full input binary; each `ComponentNode`'s exact binary slice is
/// `&full_bytes[node.offset..node.offset + node.byte_size]`.
/// Populates `node.canonical_ops`, attaches per-module `canonical_ops` to `CoreModuleInfo`,
/// and recurses into `node.nested_components`.
pub fn analyze_component(full_bytes: &[u8], node: &mut ComponentNode) -> Result<(), AbiError> {
    for nested in &mut node.nested_components {
        analyze_component(full_bytes, nested)?;
    }

    let scope = scan_component_scope(full_bytes, node)?;

    // Build reverse lookup: canonical_index -> target Core module paths wired from this canonical op.
    let mut wired_targets: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    for edge in &node.wiring.edges {
        if let WiringSource::CanonicalOp {
            canonical_index, ..
        } = &edge.source
        {
            wired_targets
                .entry(*canonical_index)
                .or_default()
                .insert(edge.target_module_path.clone());
        }
    }

    let mut ops = Vec::with_capacity(scope.raw_canonicals.len());
    for raw in &scope.raw_canonicals {
        let info = build_canonical_op_info(raw, &scope, node, &wired_targets);
        ops.push(info);
    }

    // Attach relevant canonical ops to each Core module in this Component scope.
    for module in &mut node.core_modules {
        module.canonical_ops.clear();
        for op in &ops {
            if op.associated_modules.iter().any(|p| p == &module.path) {
                module.canonical_ops.push(op.clone());
            }
        }
    }

    node.canonical_ops = ops;
    Ok(())
}

fn build_canonical_op_info(
    raw: &RawCanonicalOp,
    scope: &ComponentScope,
    node: &ComponentNode,
    wired_targets: &BTreeMap<u32, BTreeSet<String>>,
) -> CanonicalOpInfo {
    let mut options = CanonicalOptions::default();

    for opt in &raw.options {
        match opt.kind {
            RawCanonicalOptionKind::Utf8 => {
                options.string_encoding = Some(StringEncoding::Utf8);
            }
            RawCanonicalOptionKind::Utf16 => {
                options.string_encoding = Some(StringEncoding::Utf16);
            }
            RawCanonicalOptionKind::CompactUtf16 => {
                options.string_encoding = Some(StringEncoding::CompactUtf16);
            }
            RawCanonicalOptionKind::Memory(mem_idx) => {
                options.memory = Some(scope.resolve_core_memory(mem_idx, node));
            }
            RawCanonicalOptionKind::Realloc(func_idx) => {
                options.realloc = Some(scope.resolve_core_func(func_idx, node));
            }
            RawCanonicalOptionKind::PostReturn(func_idx) => {
                options.post_return = Some(scope.resolve_core_func(func_idx, node));
            }
            RawCanonicalOptionKind::Async => {
                options.is_async = true;
            }
            RawCanonicalOptionKind::Callback(func_idx) => {
                options.callback = Some(scope.resolve_core_func(func_idx, node));
            }
            RawCanonicalOptionKind::CoreType(ty_idx) => {
                options.core_type = Some(ty_idx);
            }
            RawCanonicalOptionKind::Gc => {
                options.gc = true;
            }
        }
    }

    if let Some(mem_idx) = raw.waitable_memory_index
        && options.memory.is_none()
    {
        options.memory = Some(scope.resolve_core_memory(mem_idx, node));
    }

    let core_func = raw
        .core_func_index
        .map(|idx| scope.resolve_core_func(idx, node));

    let mut associated = BTreeSet::new();
    if let Some(ref cf) = core_func
        && let Some(ref path) = cf.module_path
    {
        associated.insert(path.clone());
    }
    for entity in [
        &options.memory,
        &options.realloc,
        &options.post_return,
        &options.callback,
    ]
    .into_iter()
    .flatten()
    {
        if let Some(ref path) = entity.module_path {
            associated.insert(path.clone());
        }
    }
    if let Some(targets) = wired_targets.get(&raw.canonical_index) {
        for path in targets {
            associated.insert(path.clone());
        }
    }

    CanonicalOpInfo {
        index: raw.canonical_index,
        op: raw.op.clone(),
        is_async: raw.is_async || options.is_async,
        options,
        core_func,
        component_func_index: raw.component_func_index,
        resource_type_index: raw.resource_type_index,
        type_index: raw.type_index,
        associated_modules: associated.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;
    use crate::parser::parse_bytes;
    use crate::wiring;

    fn analyze_wat(source: &str) -> ComponentNode {
        let bytes = wat::parse_str(source).expect("valid component WAT");
        let mut report = parse_bytes(&bytes).expect("parse component");
        let mut root = report.root_component.take().expect("root component");
        wiring::analyze_component(&bytes, &mut root).expect("wiring analysis");
        analyze_component(&bytes, &mut root).expect("canonical analysis");
        root
    }

    #[test]
    fn extracts_utf8_utf16_compact_utf16_and_options() {
        let root = analyze_wat(
            r#"
            (component
              (core module $m
                (memory (export "memory") 1)
                (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) i32.const 0)
                (func (export "f_utf8") (result i32) i32.const 0)
                (func (export "cabi_post_f_utf8") (param i32) nop)
                (func (export "f_utf16") (result i32) i32.const 0)
                (func (export "f_compact") (result i32) i32.const 0)
              )
              (core instance $inst (instantiate $m))
              (func (export "u8") (result string)
                (canon lift (core func $inst "f_utf8")
                  (memory (core memory $inst "memory"))
                  (realloc (core func $inst "cabi_realloc"))
                  (post-return (core func $inst "cabi_post_f_utf8"))
                  string-encoding=utf8
                )
              )
              (func (export "u16") (result string)
                (canon lift (core func $inst "f_utf16")
                  (memory (core memory $inst "memory"))
                  (realloc (core func $inst "cabi_realloc"))
                  string-encoding=utf16
                )
              )
              (func (export "compact") (result string)
                (canon lift (core func $inst "f_compact")
                  (memory (core memory $inst "memory"))
                  (realloc (core func $inst "cabi_realloc"))
                  string-encoding=latin1+utf16
                )
              )
            )
            "#,
        );

        assert_eq!(root.canonical_ops.len(), 3);

        let op0 = &root.canonical_ops[0];
        assert_eq!(op0.op, "lift");
        assert_eq!(op0.options.string_encoding, Some(StringEncoding::Utf8));
        assert_eq!(
            op0.core_func
                .as_ref()
                .and_then(|r| r.export_name.as_deref()),
            Some("f_utf8")
        );
        assert_eq!(
            op0.core_func
                .as_ref()
                .and_then(|r| r.module_path.as_deref()),
            Some("module[0]")
        );
        assert_eq!(
            op0.options
                .memory
                .as_ref()
                .and_then(|r| r.module_path.as_deref()),
            Some("module[0]")
        );
        assert_eq!(op0.options.memory.as_ref().map(|r| r.entity_index), Some(0));
        assert_eq!(
            op0.options
                .realloc
                .as_ref()
                .and_then(|r| r.export_name.as_deref()),
            Some("cabi_realloc")
        );
        assert_eq!(
            op0.options
                .post_return
                .as_ref()
                .and_then(|r| r.export_name.as_deref()),
            Some("cabi_post_f_utf8")
        );
        assert_eq!(op0.associated_modules, vec!["module[0]".to_string()]);

        assert_eq!(
            root.canonical_ops[1].options.string_encoding,
            Some(StringEncoding::Utf16)
        );
        assert_eq!(
            root.canonical_ops[2].options.string_encoding,
            Some(StringEncoding::CompactUtf16)
        );

        // Per-module attachment
        assert_eq!(root.core_modules[0].canonical_ops.len(), 3);
    }

    #[test]
    fn extracts_resource_ops_and_associates_modules() {
        let root = analyze_wat(
            r#"
            (component
              (core module $m
                (import "env" "new" (func $new (param i32) (result i32)))
                (import "env" "drop" (func $drop (param i32)))
                (import "env" "rep" (func $rep (param i32) (result i32)))
                (func (export "use") (param i32) (result i32)
                  local.get 0
                  call $new
                  local.tee 0
                  call $rep
                  local.get 0
                  call $drop
                )
              )
              (type $r (resource (rep i32)))
              (core func $r_new (canon resource.new $r))
              (core func $r_drop (canon resource.drop $r))
              (core func $r_rep (canon resource.rep $r))
              (core instance $inst (instantiate $m
                (with "env" (instance
                  (export "new" (func $r_new))
                  (export "drop" (func $r_drop))
                  (export "rep" (func $r_rep))
                ))
              ))
              (func (export "use") (param "x" s32) (result s32)
                (canon lift (core func $inst "use"))
              )
            )
            "#,
        );

        let op_names: Vec<&str> = root.canonical_ops.iter().map(|o| o.op.as_str()).collect();
        assert_eq!(
            op_names,
            vec!["resource.new", "resource.drop", "resource.rep", "lift"]
        );
        for op in &root.canonical_ops {
            assert_eq!(op.associated_modules, vec!["module[0]".to_string()]);
        }
        assert_eq!(root.core_modules[0].canonical_ops.len(), 4);
    }

    #[test]
    fn wasip2_and_wasip3_fixtures_extract_canonical_and_async_ops() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tmp/fixtures");

        let p2 = base.join("10-component-rust-wasip2/component.wasm");
        if p2.exists() {
            let bytes = std::fs::read(&p2).expect("read wasip2");
            let mut report = parse_bytes(&bytes).expect("parse wasip2");
            let mut root = report.root_component.take().expect("root");
            wiring::analyze_component(&bytes, &mut root).expect("wiring");
            analyze_component(&bytes, &mut root).expect("canonical");

            let ops: BTreeSet<&str> = root.canonical_ops.iter().map(|o| o.op.as_str()).collect();
            assert!(ops.contains("lift"));
            assert!(ops.contains("lower"));
            assert!(ops.contains("resource.drop"));
        }

        let p3 = base.join("11-component-rust-wasip3/component.wasm");
        if p3.exists() {
            let bytes = std::fs::read(&p3).expect("read wasip3");
            let mut report = parse_bytes(&bytes).expect("parse wasip3");
            let mut root = report.root_component.take().expect("root");
            wiring::analyze_component(&bytes, &mut root).expect("wiring");
            analyze_component(&bytes, &mut root).expect("canonical");

            let ops: BTreeSet<&str> = root.canonical_ops.iter().map(|o| o.op.as_str()).collect();
            for expected in [
                "lift",
                "lower",
                "resource.drop",
                "stream.new",
                "stream.write",
                "future.read",
                "subtask.cancel",
                "subtask.drop",
                "context.get",
                "context.set",
            ] {
                assert!(
                    ops.contains(expected),
                    "missing async op {expected} in {ops:?}"
                );
            }
            assert!(
                root.canonical_ops.iter().any(|o| o.is_async),
                "expected at least one async canonical op in wasip3"
            );
        }
    }
}
