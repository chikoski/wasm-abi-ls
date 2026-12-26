use std::collections::BTreeSet;

use wasmparser::{
    AbstractHeapType, BinaryReader, BlockType, CompositeInnerType, ConstExpr, Data, DataKind,
    Element, ElementItems, ElementKind, FunctionBody, GlobalType, HeapType, MemArg, MemArgTarget,
    MemoryType, Operator, RefType, StorageType, SubType, Table, TableInit, TableType, ValType,
};

use crate::model::{
    CoreModuleInfo, EntityKind, EntitySignature, TargetFeature, TargetFeaturePrefix,
};

/// Parses a WebAssembly `"target_features"` custom section payload into `TargetFeature` entries.
///
/// Format: ULEB128 count followed by `(prefix_byte, name_string)` pairs where `'+'` = used,
/// `'-'` = disallowed, and `'='` = required. Unknown feature names are preserved verbatim.
/// Malformed or truncated payloads degrade safely without panicking.
pub fn parse_target_features_section(data: &[u8], out: &mut Vec<TargetFeature>) {
    let mut reader = BinaryReader::new(data, 0);
    let Ok(count) = reader.read_var_u32() else {
        return;
    };

    for _ in 0..count {
        if reader.eof() {
            break;
        }
        let Ok(prefix_byte) = reader.read_u8() else {
            break;
        };
        let Ok(name) = reader.read_string() else {
            break;
        };
        if name.is_empty() {
            continue;
        }
        if let Some(prefix) = TargetFeaturePrefix::from_byte(prefix_byte) {
            out.push(TargetFeature {
                prefix,
                name: name.to_string(),
            });
        }
    }
}

/// Collects WebAssembly features actually observed in a Core Wasm module's sections, types,
/// entities, constant expressions, and function body instructions.
///
/// Observed features are kept strictly separate from declared `target_features` custom section
/// entries.
#[derive(Debug, Default)]
pub struct FeatureObserver {
    observed: BTreeSet<&'static str>,
}

impl FeatureObserver {
    pub fn new() -> Self {
        Self {
            observed: BTreeSet::new(),
        }
    }

    fn insert(&mut self, feature: &'static str) {
        self.observed.insert(feature);
    }

    /// Returns all observed feature names sorted lexicographically and deduplicated.
    pub fn into_sorted_vec(self) -> Vec<String> {
        self.observed.into_iter().map(str::to_string).collect()
    }

    pub fn observe_val_type(&mut self, vt: ValType) {
        match vt {
            ValType::V128 => self.insert("simd128"),
            ValType::Ref(rt) => {
                self.insert("reference-types");
                self.observe_ref_type(rt);
            }
            ValType::I32 | ValType::I64 | ValType::F32 | ValType::F64 => {}
        }
    }

    pub fn observe_ref_type(&mut self, rt: RefType) {
        self.observe_heap_type(rt.heap_type());
    }

    pub fn observe_heap_type(&mut self, hty: HeapType) {
        match hty {
            HeapType::Abstract { shared, ty } => {
                if shared {
                    self.insert("atomics");
                }
                match ty {
                    AbstractHeapType::Func => {}
                    AbstractHeapType::Extern => self.insert("reference-types"),
                    AbstractHeapType::Any
                    | AbstractHeapType::None
                    | AbstractHeapType::NoExtern
                    | AbstractHeapType::NoFunc
                    | AbstractHeapType::Eq
                    | AbstractHeapType::Struct
                    | AbstractHeapType::Array
                    | AbstractHeapType::I31 => {
                        self.insert("gc");
                        self.insert("reference-types");
                    }
                    AbstractHeapType::Exn | AbstractHeapType::NoExn => {
                        self.insert("exception-handling");
                        self.insert("reference-types");
                    }
                    AbstractHeapType::Cont | AbstractHeapType::NoCont => {
                        self.insert("reference-types");
                    }
                }
            }
            HeapType::Concrete(_) => {
                self.insert("reference-types");
            }
            HeapType::Exact(_) => {
                self.insert("gc");
                self.insert("reference-types");
            }
        }
    }

    fn observe_storage_type(&mut self, st: StorageType) {
        match st {
            StorageType::I8 | StorageType::I16 => self.insert("gc"),
            StorageType::Val(vt) => self.observe_val_type(vt),
        }
    }

    pub fn observe_rec_group(&mut self, in_rec_group: bool, sub_types: &[SubType]) {
        if in_rec_group {
            self.insert("gc");
        }
        for sub_ty in sub_types {
            if !sub_ty.is_final || !sub_ty.supertype_idxs.is_empty() {
                self.insert("gc");
            }
            if sub_ty.composite_type.shared {
                self.insert("atomics");
            }
            match &sub_ty.composite_type.inner {
                CompositeInnerType::Func(func_ty) => {
                    if func_ty.results().len() > 1 {
                        self.insert("multivalue");
                    }
                    for &p in func_ty.params() {
                        self.observe_val_type(p);
                    }
                    for &r in func_ty.results() {
                        self.observe_val_type(r);
                    }
                }
                CompositeInnerType::Struct(st) => {
                    self.insert("gc");
                    for field in st.fields.iter() {
                        self.observe_storage_type(field.element_type);
                    }
                }
                CompositeInnerType::Array(arr) => {
                    self.insert("gc");
                    self.observe_storage_type(arr.0.element_type);
                }
                CompositeInnerType::Cont(_) => {}
            }
        }
    }

    pub fn observe_memory_type(&mut self, mt: MemoryType) {
        if mt.memory64 {
            self.insert("memory64");
        }
        if mt.shared {
            self.insert("atomics");
        }
    }

    pub fn observe_table_type(&mut self, tt: TableType) {
        if tt.table64 {
            self.insert("memory64");
        }
        if tt.shared {
            self.insert("atomics");
        }
        if tt.element_type != RefType::FUNCREF {
            self.insert("reference-types");
            self.observe_ref_type(tt.element_type);
        }
    }

    pub fn observe_table(&mut self, table: &Table<'_>) {
        self.observe_table_type(table.ty);
        if let TableInit::Expr(expr) = &table.init {
            self.insert("reference-types");
            self.observe_const_expr(expr);
        }
    }

    pub fn observe_global_type(&mut self, gt: GlobalType, is_imported: bool) {
        self.observe_val_type(gt.content_type);
        if gt.shared {
            self.insert("atomics");
        }
        if is_imported && gt.mutable {
            self.insert("mutable-globals");
        }
    }

    pub fn observe_tag(&mut self) {
        self.insert("exception-handling");
    }

    pub fn observe_data_count_section(&mut self) {
        self.insert("bulk-memory");
    }

    pub fn observe_element(&mut self, elem: &Element<'_>) {
        match &elem.kind {
            ElementKind::Passive => {
                self.insert("bulk-memory");
            }
            ElementKind::Declared => {
                self.insert("reference-types");
            }
            ElementKind::Active {
                table_index,
                offset_expr,
            } => {
                if table_index.is_some_and(|idx| idx > 0) {
                    self.insert("reference-types");
                }
                self.observe_const_expr(offset_expr);
            }
        }
        if let ElementItems::Expressions(ref_ty, exprs) = &elem.items {
            self.insert("reference-types");
            self.observe_ref_type(*ref_ty);
            for expr_res in exprs.clone() {
                let Ok(expr) = expr_res else {
                    break;
                };
                self.observe_const_expr(&expr);
            }
        }
    }

    pub fn observe_data(&mut self, data: &Data<'_>) {
        match &data.kind {
            DataKind::Passive => {
                self.insert("bulk-memory");
            }
            DataKind::Active {
                memory_index,
                offset_expr,
            } => {
                if *memory_index > 0 {
                    self.insert("multi-memory");
                }
                self.observe_const_expr(offset_expr);
            }
        }
    }

    pub fn observe_const_expr(&mut self, expr: &ConstExpr<'_>) {
        let reader = expr.get_operators_reader();
        for op_res in reader {
            let Ok(op) = op_res else {
                break;
            };
            self.observe_operator(&op);
            if matches!(
                op,
                Operator::I32Add
                    | Operator::I32Sub
                    | Operator::I32Mul
                    | Operator::I64Add
                    | Operator::I64Sub
                    | Operator::I64Mul
            ) {
                self.insert("extended-const");
            }
        }
    }

    pub fn observe_function_operators(&mut self, body: &FunctionBody<'_>) {
        let Ok(ops) = body.get_operators_reader() else {
            return;
        };
        for op_res in ops {
            let Ok(op) = op_res else {
                break;
            };
            self.observe_operator(&op);
        }
    }

    pub fn observe_module_summary(&mut self, info: &CoreModuleInfo) {
        if info.memories.len() > 1 {
            self.insert("multi-memory");
        }
        if info.tables.len() > 1 {
            self.insert("reference-types");
        }
        for exp in &info.exports {
            if exp.kind == EntityKind::Tag {
                self.insert("exception-handling");
            }
            if let Some(EntitySignature::Global(g)) = &exp.signature
                && g.mutable
            {
                self.insert("mutable-globals");
            }
        }
    }

    fn observe_block_type(&mut self, blockty: BlockType) {
        match blockty {
            BlockType::Empty => {}
            BlockType::Type(vt) => self.observe_val_type(vt),
            BlockType::FuncType(_) => self.insert("multivalue"),
        }
    }

    fn observe_memarg(&mut self, memarg: &MemArg) {
        match memarg.target {
            MemArgTarget::Memory(mem) if mem > 0 => self.insert("multi-memory"),
            MemArgTarget::Memory(_) => {}
            MemArgTarget::Array(_) => self.insert("gc"),
        }
        if memarg.offset > u64::from(u32::MAX) {
            self.insert("memory64");
        }
        if memarg.ordering.is_some() {
            self.insert("atomics");
        }
    }

    pub fn observe_operator(&mut self, op: &Operator<'_>) {
        for &feat in proposal_features_for_operator(op) {
            self.insert(feat);
        }

        if let Some(memarg) = operator_memarg(op) {
            self.observe_memarg(memarg);
        }

        match op {
            Operator::Block { blockty }
            | Operator::Loop { blockty }
            | Operator::If { blockty }
            | Operator::Try { blockty } => {
                self.observe_block_type(*blockty);
            }
            Operator::TryTable { try_table } => {
                self.observe_block_type(try_table.ty);
            }
            Operator::CallIndirect { table_index, .. }
            | Operator::ReturnCallIndirect { table_index, .. }
                if *table_index > 0 =>
            {
                self.insert("reference-types");
            }
            Operator::ReturnCallRef { .. } => {
                self.insert("tail-call");
            }
            Operator::MemorySize { mem }
            | Operator::MemoryGrow { mem }
            | Operator::MemoryInit { mem, .. }
            | Operator::MemoryFill { mem }
            | Operator::MemoryDiscard { mem }
                if *mem > 0 =>
            {
                self.insert("multi-memory");
            }
            Operator::MemoryCopy { dst_mem, src_mem } if *dst_mem > 0 || *src_mem > 0 => {
                self.insert("multi-memory");
            }
            Operator::TableInit { table, .. } if *table > 0 => {
                self.insert("reference-types");
            }
            Operator::TableCopy {
                dst_table,
                src_table,
            } if *dst_table > 0 || *src_table > 0 => {
                self.insert("reference-types");
            }
            Operator::TypedSelect { ty } => {
                self.observe_val_type(*ty);
            }
            Operator::TypedSelectMulti { tys } => {
                for &ty in tys {
                    self.observe_val_type(ty);
                }
                if tys.len() > 1 {
                    self.insert("multivalue");
                }
            }
            Operator::RefNull { hty }
            | Operator::RefTestNonNull { hty }
            | Operator::RefTestNullable { hty }
            | Operator::RefCastNonNull { hty }
            | Operator::RefCastNullable { hty }
            | Operator::RefCastDescEqNonNull { hty }
            | Operator::RefCastDescEqNullable { hty } => {
                self.observe_heap_type(*hty);
            }
            Operator::BrOnCast {
                from_ref_type,
                to_ref_type,
                ..
            }
            | Operator::BrOnCastFail {
                from_ref_type,
                to_ref_type,
                ..
            }
            | Operator::BrOnCastDescEq {
                from_ref_type,
                to_ref_type,
                ..
            }
            | Operator::BrOnCastDescEqFail {
                from_ref_type,
                to_ref_type,
                ..
            } => {
                self.observe_ref_type(*from_ref_type);
                self.observe_ref_type(*to_ref_type);
            }
            _ => {}
        }
    }
}

fn proposal_features_for_operator(op: &Operator<'_>) -> &'static [&'static str] {
    macro_rules! classify_op {
        ($( @$proposal:ident $op:ident $({ $($arg:ident: $argty:ty),* })? => $visit:ident ($($ann:tt)*))*) => {
            match op {
                $(
                    Operator::$op { .. } => classify_op!(proposal @$proposal),
                )*
                _ => &[],
            }
        };
        (proposal @sign_extension) => { &["sign-ext"] };
        (proposal @saturating_float_to_int) => { &["nontrapping-fptoint"] };
        (proposal @bulk_memory) => { &["bulk-memory"] };
        (proposal @reference_types) => { &["reference-types"] };
        (proposal @function_references) => { &["reference-types"] };
        (proposal @tail_call) => { &["tail-call"] };
        (proposal @threads) => { &["atomics"] };
        (proposal @shared_everything_threads) => { &["atomics"] };
        (proposal @acquire_release_atomics) => { &["atomics"] };
        (proposal @simd) => { &["simd128"] };
        (proposal @relaxed_simd) => { &["simd128", "relaxed-simd"] };
        (proposal @exceptions) => { &["exception-handling"] };
        (proposal @legacy_exceptions) => { &["exception-handling"] };
        (proposal @gc) => { &["gc"] };
        (proposal @custom_descriptors) => { &["gc"] };
        (proposal @$other:ident) => { &[] };
    }
    wasmparser::for_each_operator!(classify_op)
}

fn operator_memarg<'a>(op: &'a Operator<'_>) -> Option<&'a MemArg> {
    macro_rules! extract_memarg {
        ($( @$proposal:ident $op:ident $({ $($arg:ident: $argty:ty),* })? => $visit:ident ($($ann:tt)*))*) => {{
            $(
                extract_memarg!(@check op, $op $({ $($arg: $argty),* })?);
            )*
            None
        }};
        (@check $op_val:ident, $op:ident { memarg: $ty:ty $(, $rest_arg:ident: $rest_ty:ty)* }) => {
            if let Operator::$op { memarg, .. } = $op_val {
                return Some(memarg);
            }
        };
        (@check $op_val:ident, $op:ident $({ $($arg:ident: $argty:ty),* })?) => {};
    }
    wasmparser::for_each_operator!(extract_memarg)
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;
    use crate::{analyze_bytes, analyze_file};

    fn encode_uleb128(mut value: u32, out: &mut Vec<u8>) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn encode_target_features_payload(entries: &[(u8, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        encode_uleb128(entries.len() as u32, &mut buf);
        for &(prefix, name) in entries {
            buf.push(prefix);
            encode_uleb128(name.len() as u32, &mut buf);
            buf.extend_from_slice(name.as_bytes());
        }
        buf
    }

    fn append_custom_section(wasm: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
        let mut content = Vec::new();
        encode_uleb128(name.len() as u32, &mut content);
        content.extend_from_slice(name.as_bytes());
        content.extend_from_slice(data);

        let mut out = wasm.to_vec();
        out.push(0x00);
        encode_uleb128(content.len() as u32, &mut out);
        out.extend_from_slice(&content);
        out
    }

    fn observed_set(wat_src: &str) -> BTreeSet<String> {
        let bytes = wat::parse_str(wat_src).expect("valid wat");
        let report = analyze_bytes(&bytes).expect("analyze succeeds");
        let core = report.core_module.expect("core module");
        core.observed_features.into_iter().collect()
    }

    #[test]
    fn target_feature_prefix_helpers_and_formatting() {
        assert_eq!(
            TargetFeaturePrefix::from_byte(b'+'),
            Some(TargetFeaturePrefix::Used)
        );
        assert_eq!(
            TargetFeaturePrefix::from_byte(b'-'),
            Some(TargetFeaturePrefix::Disallowed)
        );
        assert_eq!(
            TargetFeaturePrefix::from_byte(b'='),
            Some(TargetFeaturePrefix::Required)
        );
        assert_eq!(TargetFeaturePrefix::from_byte(b'?'), None);

        let f_used = TargetFeature {
            prefix: TargetFeaturePrefix::Used,
            name: "simd128".to_string(),
        };
        let f_disallowed = TargetFeature {
            prefix: TargetFeaturePrefix::Disallowed,
            name: "atomics".to_string(),
        };
        let f_required = TargetFeature {
            prefix: TargetFeaturePrefix::Required,
            name: "bulk-memory".to_string(),
        };

        assert_eq!(f_used.prefix.as_prefix_char(), '+');
        assert_eq!(f_used.prefix.as_str(), "+");
        assert_eq!(f_used.formatted(), "+simd128");
        assert_eq!(f_used.to_string(), "+simd128");

        assert_eq!(f_disallowed.prefix.as_prefix_char(), '-');
        assert_eq!(f_disallowed.prefix.as_str(), "-");
        assert_eq!(f_disallowed.formatted(), "-atomics");

        assert_eq!(f_required.prefix.as_prefix_char(), '=');
        assert_eq!(f_required.prefix.as_str(), "=");
        assert_eq!(f_required.formatted(), "=bulk-memory");

        // Verify JSON serialization roundtrip with kebab-case prefix.
        let json = serde_json::to_string(&f_disallowed).expect("serialize");
        assert!(json.contains("\"disallowed\""), "got {json}");
        let decoded: TargetFeature = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, f_disallowed);
    }

    #[test]
    fn parses_target_features_all_prefixes_and_unknown_names() {
        let payload = encode_target_features_payload(&[
            (b'+', "simd128"),
            (b'-', "atomics"),
            (b'=', "bulk-memory"),
            (b'+', "custom-vendor-feature-2099"),
        ]);

        let mut mod_enc = wasm_encoder::Module::new();
        mod_enc.section(&wasm_encoder::CustomSection {
            name: Cow::Borrowed("target_features"),
            data: Cow::Borrowed(&payload),
        });
        let bytes = mod_enc.finish();

        let report = analyze_bytes(&bytes).expect("analyze succeeds");
        let core = report.core_module.expect("core module");
        let formatted: Vec<String> = core
            .declared_target_features
            .iter()
            .map(TargetFeature::formatted)
            .collect();
        assert_eq!(
            formatted,
            vec![
                "+simd128",
                "-atomics",
                "=bulk-memory",
                "+custom-vendor-feature-2099"
            ]
        );
        // Declared features must NOT leak into observed_features.
        assert!(core.observed_features.is_empty());
    }

    #[test]
    fn handles_malformed_target_features_and_producers_without_panicking() {
        let cases: &[&[u8]] = &[
            &[],
            // Huge count with no remaining bytes (must not OOM)
            &[0xff, 0xff, 0xff, 0xff, 0x0f],
            // Count = 2, only 1 valid entry
            &[0x02, b'+', 0x07, b's', b'i', b'm', b'd', b'1', b'2', b'8'],
            // Truncated string length
            &[0x01, b'+', 0x20, b'a', b'b'],
            // Invalid UTF-8 bytes
            &[0x01, b'+', 0x02, 0xff, 0xfe],
            // Unknown prefix byte followed by a valid entry
            &[
                0x02, b'?', 0x03, b'b', b'a', b'd', b'+', 0x04, b'g', b'o', b'o', b'd',
            ],
            // Empty feature name
            &[0x01, b'+', 0x00],
        ];

        for (i, payload) in cases.iter().enumerate() {
            let mut mod_enc = wasm_encoder::Module::new();
            mod_enc.section(&wasm_encoder::CustomSection {
                name: Cow::Borrowed("target_features"),
                data: Cow::Borrowed(payload),
            });
            mod_enc.section(&wasm_encoder::CustomSection {
                name: Cow::Borrowed("producers"),
                data: Cow::Borrowed(payload),
            });
            let bytes = mod_enc.finish();
            let report = analyze_bytes(&bytes).unwrap_or_else(|e| {
                panic!("case {i} must not fail on malformed custom sections: {e}")
            });
            let core = report.core_module.expect("core module");
            if i == 2 {
                assert_eq!(core.declared_target_features.len(), 1);
                assert_eq!(core.declared_target_features[0].formatted(), "+simd128");
            }
            if i == 5 {
                assert_eq!(core.declared_target_features.len(), 1);
                assert_eq!(core.declared_target_features[0].formatted(), "+good");
            }

            // Also verify malformed custom sections on a Component never panic or fail.
            let mut comp_enc = wasm_encoder::Component::new();
            comp_enc.section(&wasm_encoder::CustomSection {
                name: Cow::Borrowed("target_features"),
                data: Cow::Borrowed(payload),
            });
            comp_enc.section(&wasm_encoder::CustomSection {
                name: Cow::Borrowed("producers"),
                data: Cow::Borrowed(payload),
            });
            let comp_bytes = comp_enc.finish();
            let comp_report = analyze_bytes(&comp_bytes).unwrap_or_else(|e| {
                panic!("component case {i} must not fail on malformed custom sections: {e}")
            });
            assert!(comp_report.root_component.is_some());
        }
    }

    #[test]
    fn parses_producers_and_target_features_on_core_root_and_nested_components() {
        let mut inner_core = wasm_encoder::Module::new();
        let mut core_prods = wasm_encoder::ProducersSection::new();
        let mut lang_field = wasm_encoder::ProducersField::new();
        lang_field.value("Rust", "1.88.0");
        let mut sdk_field = wasm_encoder::ProducersField::new();
        sdk_field.value("wasi-sdk", "25.0");
        let mut custom_field = wasm_encoder::ProducersField::new();
        custom_field.value("my-tool", "3.2.1");
        core_prods.field("language", &lang_field);
        core_prods.field("sdk", &sdk_field);
        core_prods.field("custom-meta", &custom_field);
        inner_core.section(&core_prods);
        let core_tf = encode_target_features_payload(&[(b'+', "bulk-memory"), (b'=', "simd128")]);
        inner_core.section(&wasm_encoder::CustomSection {
            name: Cow::Borrowed("target_features"),
            data: Cow::Borrowed(&core_tf),
        });

        let mut nested_comp = wasm_encoder::Component::new();
        nested_comp.section(&wasm_encoder::ModuleSection(&inner_core));
        let mut nested_prods = wasm_encoder::ProducersSection::new();
        let mut nested_proc = wasm_encoder::ProducersField::new();
        nested_proc.value("wit-component", "0.220.0");
        nested_prods.field("processed-by", &nested_proc);
        nested_comp.section(&nested_prods);
        let nested_tf = encode_target_features_payload(&[(b'-', "atomics")]);
        nested_comp.section(&wasm_encoder::CustomSection {
            name: Cow::Borrowed("target_features"),
            data: Cow::Borrowed(&nested_tf),
        });

        let mut root_comp = wasm_encoder::Component::new();
        root_comp.section(&wasm_encoder::NestedComponentSection(&nested_comp));
        let mut root_prods = wasm_encoder::ProducersSection::new();
        let mut root_proc = wasm_encoder::ProducersField::new();
        root_proc.value("wac", "0.7.0");
        root_prods.field("processed-by", &root_proc);
        root_comp.section(&root_prods);
        let root_tf = encode_target_features_payload(&[(b'+', "reference-types")]);
        root_comp.section(&wasm_encoder::CustomSection {
            name: Cow::Borrowed("target_features"),
            data: Cow::Borrowed(&root_tf),
        });

        let bytes = root_comp.finish();
        let report = analyze_bytes(&bytes).expect("analyze nested component");
        let root = report.root_component.expect("root component");

        assert_eq!(root.producers.len(), 1);
        assert_eq!(root.producers[0].field, "processed-by");
        assert_eq!(root.producers[0].entries[0].name, "wac");
        assert_eq!(root.declared_target_features.len(), 1);
        assert_eq!(
            root.declared_target_features[0].formatted(),
            "+reference-types"
        );

        let nested = &root.nested_components[0];
        assert_eq!(nested.producers.len(), 1);
        assert_eq!(nested.producers[0].entries[0].name, "wit-component");
        assert_eq!(nested.declared_target_features.len(), 1);
        assert_eq!(nested.declared_target_features[0].formatted(), "-atomics");

        let core = &nested.core_modules[0];
        let fields: Vec<&str> = core.producers.iter().map(|p| p.field.as_str()).collect();
        assert_eq!(fields, vec!["language", "sdk", "custom-meta"]);
        assert_eq!(core.declared_target_features.len(), 2);
        assert_eq!(core.declared_target_features[0].formatted(), "+bulk-memory");
        assert_eq!(core.declared_target_features[1].formatted(), "=simd128");
    }

    #[test]
    fn stripped_module_has_empty_declarations_and_accurate_observed_features() {
        // Mirrors 04-core-stripped-features: no custom sections at all, uses memory.fill + v128.const.
        let wasm = wat::parse_str(
            r#"
            (module
              (memory (export "memory") 1)
              (func (export "fill_and_simd") (result v128)
                i32.const 0
                i32.const 1
                i32.const 16
                memory.fill
                v128.const i32x4 1 2 3 4
              )
            )
            "#,
        )
        .expect("valid wat");

        let report = analyze_bytes(&wasm).expect("analyze stripped module");
        let core = report.core_module.expect("core module");
        assert!(!core.has_name_section);
        assert!(core.producers.is_empty());
        assert!(core.declared_target_features.is_empty());
        assert_eq!(core.observed_features, vec!["bulk-memory", "simd128"]);
    }

    #[test]
    fn observes_strict_separation_between_declaration_and_observation() {
        // Declares -simd128 and +tail-call, while actually executing v128.const and NO tail-call.
        let base = wat::parse_str(
            r#"
            (module
              (func (export "simd_only") (result i32)
                v128.const i32x4 1 2 3 4
                i32x4.extract_lane 0
              )
            )
            "#,
        )
        .expect("valid wat");
        let tf = encode_target_features_payload(&[(b'-', "simd128"), (b'+', "tail-call")]);
        let wasm = append_custom_section(&base, "target_features", &tf);

        let report = analyze_bytes(&wasm).expect("analyze");
        let core = report.core_module.expect("core module");
        let declared: Vec<String> = core
            .declared_target_features
            .iter()
            .map(TargetFeature::formatted)
            .collect();
        assert_eq!(declared, vec!["-simd128", "+tail-call"]);
        assert_eq!(core.observed_features, vec!["simd128"]);
    }

    #[test]
    fn observes_mvp_only_module_has_no_post_mvp_features() {
        let obs = observed_set(
            r#"
            (module
              (memory 1)
              (table 1 funcref)
              (global (mut i32) (i32.const 0))
              (data (i32.const 0) "hi")
              (func $f (param i32) (result i32)
                local.get 0
                i32.const 1
                i32.add
              )
              (elem (i32.const 0) $f)
              (export "f" (func $f))
            )
            "#,
        );
        assert!(obs.is_empty(), "expected no post-MVP features, got {obs:?}");
    }

    #[test]
    fn observes_simd128_and_relaxed_simd() {
        let obs = observed_set(
            r#"
            (module
              (func (param v128 v128) (result v128)
                local.get 0
                local.get 1
                i8x16.relaxed_swizzle
              )
            )
            "#,
        );
        assert!(obs.contains("simd128"));
        assert!(obs.contains("relaxed-simd"));
    }

    #[test]
    fn observes_bulk_memory_passive_data_and_ops() {
        let obs = observed_set(
            r#"
            (module
              (memory 1)
              (data "hello")
              (func
                i32.const 0
                i32.const 0
                i32.const 5
                memory.init 0
                data.drop 0
              )
            )
            "#,
        );
        assert!(obs.contains("bulk-memory"));
    }

    #[test]
    fn observes_multi_memory_and_memory64() {
        let obs = observed_set(
            r#"
            (module
              (memory $m0 1 2)
              (memory $m1 i64 1 4)
              (func (result i32)
                i64.const 0
                i32.load $m1
              )
            )
            "#,
        );
        assert!(obs.contains("multi-memory"));
        assert!(obs.contains("memory64"));
    }

    #[test]
    fn observes_atomics_instructions_and_shared_memory() {
        let obs = observed_set(
            r#"
            (module
              (memory 1 2 shared)
              (func (result i32)
                i32.const 0
                i32.const 1
                i32.atomic.rmw.add
              )
            )
            "#,
        );
        assert!(obs.contains("atomics"));
    }

    #[test]
    fn observes_tail_call() {
        let obs = observed_set(
            r#"
            (module
              (func $target (result i32) i32.const 7)
              (func (export "go") (result i32)
                return_call $target
              )
            )
            "#,
        );
        assert!(obs.contains("tail-call"));
    }

    #[test]
    fn observes_exception_handling() {
        let obs = observed_set(
            r#"
            (module
              (tag $e (param i32))
              (func (export "boom")
                block $caught (result i32)
                  try_table (catch $e $caught)
                    i32.const 42
                    throw $e
                  end
                  i32.const 0
                end
                drop
              )
            )
            "#,
        );
        assert!(obs.contains("exception-handling"));
    }

    #[test]
    fn observes_gc_struct_array_and_ops() {
        let obs = observed_set(
            r#"
            (module
              (type $pair (struct (field i32) (field i32)))
              (func (export "mk") (result (ref $pair))
                i32.const 1
                i32.const 2
                struct.new $pair
              )
            )
            "#,
        );
        assert!(obs.contains("gc"));
        assert!(obs.contains("reference-types"));
    }

    #[test]
    fn observes_reference_types_multivalue_mutable_globals_sign_ext_nontrapping_and_extended_const()
    {
        let obs = observed_set(
            r#"
            (module
              (import "env" "g_imp" (global (mut i32)))
              (global $base i32 (i32.const 16))
              (global $computed i32 (i32.add (global.get $base) (i32.const 32)))
              (global (export "g_exp") (mut i64) (i64.const 1))

              (func (export "combo") (param externref f32 i32) (result i32 i32)
                local.get 0
                ref.is_null
                drop
                local.get 1
                i32.trunc_sat_f32_s
                local.get 2
                i32.extend8_s
              )
            )
            "#,
        );
        assert!(obs.contains("reference-types"), "obs={obs:?}");
        assert!(obs.contains("multivalue"), "obs={obs:?}");
        assert!(obs.contains("mutable-globals"), "obs={obs:?}");
        assert!(obs.contains("sign-ext"), "obs={obs:?}");
        assert!(obs.contains("nontrapping-fptoint"), "obs={obs:?}");
        assert!(obs.contains("extended-const"), "obs={obs:?}");
    }

    #[test]
    fn json_omits_empty_feature_fields_and_roundtrips_populated_fields() {
        let mvp = wat::parse_str("(module (func (export \"noop\")))").expect("valid wat");
        let mvp_report = analyze_bytes(&mvp).expect("analyze mvp");
        let mvp_json = serde_json::to_string(&mvp_report).expect("serialize mvp");
        assert!(!mvp_json.contains("declared_target_features"));
        assert!(!mvp_json.contains("observed_features"));
        let decoded_mvp: crate::AnalysisReport =
            serde_json::from_str(&mvp_json).expect("deserialize mvp");
        assert_eq!(decoded_mvp, mvp_report);

        let base = wat::parse_str(
            r#"
            (module
              (func (export "f") (result i32 i32)
                block (result i32 i32)
                  i32.const 1
                  i32.const 2
                end
              )
            )
            "#,
        )
        .expect("valid wat");
        let tf = encode_target_features_payload(&[(b'+', "multivalue"), (b'=', "mutable-globals")]);
        let wasm = append_custom_section(&base, "target_features", &tf);
        let report = analyze_bytes(&wasm).expect("analyze populated");
        let json = serde_json::to_string(&report).expect("serialize populated");
        assert!(json.contains("declared_target_features"));
        assert!(json.contains("observed_features"));
        let decoded: crate::AnalysisReport =
            serde_json::from_str(&json).expect("deserialize populated");
        assert_eq!(decoded, report);
    }

    #[test]
    fn verifies_prebuilt_phase3_fixtures_when_available() {
        let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tmp/fixtures");
        if !fixtures_dir.exists() {
            return;
        }

        // 03-core-reactor-lowlevel
        let f03 = fixtures_dir.join("03-core-reactor-lowlevel/module.wasm");
        if f03.exists() {
            let report = analyze_file(&f03).expect("analyze 03");
            let core = report.core_module.expect("core");
            let declared: BTreeSet<String> = core
                .declared_target_features
                .iter()
                .map(TargetFeature::formatted)
                .collect();
            for expected in [
                "+simd128",
                "+bulk-memory",
                "+memory64",
                "+multi-memory",
                "-atomics",
            ] {
                assert!(
                    declared.contains(expected),
                    "03 missing declared {expected}: {declared:?}"
                );
            }
            let observed: BTreeSet<&str> =
                core.observed_features.iter().map(String::as_str).collect();
            for expected in ["simd128", "bulk-memory", "memory64", "multi-memory"] {
                assert!(
                    observed.contains(expected),
                    "03 missing observed {expected}: {observed:?}"
                );
            }
            assert!(!observed.contains("atomics"));
        }

        // 04-core-stripped-features
        let f04 = fixtures_dir.join("04-core-stripped-features/module.wasm");
        if f04.exists() {
            let report = analyze_file(&f04).expect("analyze 04");
            let core = report.core_module.expect("core");
            assert!(!core.has_name_section);
            assert!(core.producers.is_empty());
            assert!(core.declared_target_features.is_empty());
            let observed: BTreeSet<&str> =
                core.observed_features.iter().map(String::as_str).collect();
            assert!(observed.contains("simd128"));
            assert!(observed.contains("bulk-memory"));
        }

        // 05-core-rust-wasip1
        let f05 = fixtures_dir.join("05-core-rust-wasip1/module.wasm");
        if f05.exists() {
            let report = analyze_file(&f05).expect("analyze 05");
            let core = report.core_module.expect("core");
            assert!(!core.producers.is_empty());
            let declared: BTreeSet<String> = core
                .declared_target_features
                .iter()
                .map(TargetFeature::formatted)
                .collect();
            for expected in [
                "+bulk-memory",
                "+multivalue",
                "+mutable-globals",
                "+reference-types",
            ] {
                assert!(
                    declared.contains(expected),
                    "05 missing declared {expected}: {declared:?}"
                );
            }
        }

        // 06-core-rust-wasip1-threads
        let f06 = fixtures_dir.join("06-core-rust-wasip1-threads/module.wasm");
        if f06.exists() {
            let report = analyze_file(&f06).expect("analyze 06");
            let core = report.core_module.expect("core");
            let declared: BTreeSet<String> = core
                .declared_target_features
                .iter()
                .map(TargetFeature::formatted)
                .collect();
            for expected in [
                "+atomics",
                "+bulk-memory",
                "+mutable-globals",
                "+reference-types",
            ] {
                assert!(
                    declared.contains(expected),
                    "06 missing declared {expected}: {declared:?}"
                );
            }
            let observed: BTreeSet<&str> =
                core.observed_features.iter().map(String::as_str).collect();
            assert!(
                observed.contains("atomics"),
                "06 missing observed atomics: {observed:?}"
            );
            assert!(
                observed.contains("bulk-memory"),
                "06 missing observed bulk-memory: {observed:?}"
            );
        }

        // 10-component-rust-wasip2 & 11-component-rust-wasip3
        for case in ["10-component-rust-wasip2", "11-component-rust-wasip3"] {
            let path = fixtures_dir.join(case).join("component.wasm");
            if path.exists() {
                let report = analyze_file(&path).unwrap_or_else(|e| panic!("analyze {case}: {e}"));
                let declared: BTreeSet<String> = report
                    .all_core_modules()
                    .into_iter()
                    .flat_map(|m| m.declared_target_features.iter())
                    .chain(
                        report
                            .all_components()
                            .into_iter()
                            .flat_map(|c| c.declared_target_features.iter()),
                    )
                    .map(TargetFeature::formatted)
                    .collect();
                for expected in ["+bulk-memory", "+multivalue", "+reference-types"] {
                    assert!(
                        declared.contains(expected),
                        "{case} missing declared {expected}: {declared:?}"
                    );
                }
            }
        }

        // 15-diag-lowlevel-mismatch
        let f15 = fixtures_dir.join("15-diag-lowlevel-mismatch/component.wasm");
        if f15.exists() {
            let report = analyze_file(&f15).expect("analyze 15");
            let modules = report.all_core_modules();
            assert_eq!(modules.len(), 2);
            let m1 = modules[1];
            let declared: BTreeSet<String> = m1
                .declared_target_features
                .iter()
                .map(TargetFeature::formatted)
                .collect();
            assert!(declared.contains("-simd128"), "15 m1 declared={declared:?}");
            assert!(declared.contains("+atomics"), "15 m1 declared={declared:?}");
            let observed: BTreeSet<&str> =
                m1.observed_features.iter().map(String::as_str).collect();
            assert!(observed.contains("simd128"), "15 m1 observed={observed:?}");
            assert!(observed.contains("atomics"), "15 m1 observed={observed:?}");
        }
    }
}
