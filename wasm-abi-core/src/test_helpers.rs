//! Deterministic programmatic WebAssembly binary generators for tests (Issue #4).

use wasm_encoder::{
    Component, ComponentExportKind, EntityType, ExportKind, ExportSection, Function,
    FunctionSection, ImportSection, Instruction, MemorySection, MemoryType, Module, ModuleSection,
    TypeSection, ValType,
};

/// Builds a deterministic standalone Core Wasm module with typed imports, exports, and memory.
pub fn build_single_core_module() -> Vec<u8> {
    let mut module = Module::new();

    let mut types = TypeSection::new();
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]);
    module.section(&types);

    let mut imports = ImportSection::new();
    imports.import("env", "helper", EntityType::Function(0));
    module.section(&imports);

    let mut functions = FunctionSection::new();
    functions.function(0);
    module.section(&functions);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 1,
        maximum: Some(4),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    module.section(&memories);

    let mut exports = ExportSection::new();
    exports.export("add", ExportKind::Func, 1);
    exports.export("memory", ExportKind::Memory, 0);
    module.section(&exports);

    let mut codes = wasm_encoder::CodeSection::new();
    let mut func = Function::new([]);
    func.instruction(&Instruction::LocalGet(0));
    func.instruction(&Instruction::LocalGet(1));
    func.instruction(&Instruction::Call(0));
    func.instruction(&Instruction::End);
    codes.function(&func);
    module.section(&codes);

    module.finish()
}

/// Builds a deterministic Component containing multiple Core modules (producer + consumer).
pub fn build_multi_module_component() -> Vec<u8> {
    wat::parse_str(
        r#"
        (component
          (core module $provider
            (func (export "value") (result i32)
              i32.const 41
            )
          )
          (core module $consumer
            (import "prov" "value" (func $val (result i32)))
            (func (export "run") (result i32)
              call $val
              i32.const 1
              i32.add
            )
          )
          (core instance $p (instantiate $provider))
          (core instance $c (instantiate $consumer
            (with "prov" (instance (export "value" (func $p "value"))))
          ))
          (func (export "run") (result s32)
            (canon lift (core func $c "run"))
          )
        )
        "#,
    )
    .expect("valid multi-module component WAT")
}

/// Builds a deterministic Component containing both a root Core module and a nested Component
/// with its own Core module.
pub fn build_nested_component() -> Vec<u8> {
    let mut outer_mod = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I32]);
    outer_mod.section(&types);
    let mut funcs = FunctionSection::new();
    funcs.function(0);
    outer_mod.section(&funcs);
    let mut exports = ExportSection::new();
    exports.export("outer_val", ExportKind::Func, 0);
    outer_mod.section(&exports);
    let mut codes = wasm_encoder::CodeSection::new();
    let mut body = Function::new([]);
    body.instruction(&Instruction::I32Const(10));
    body.instruction(&Instruction::End);
    codes.function(&body);
    outer_mod.section(&codes);

    let mut inner_mod = Module::new();
    let mut inner_types = TypeSection::new();
    inner_types.ty().function([], [ValType::I32]);
    inner_mod.section(&inner_types);
    let mut inner_funcs = FunctionSection::new();
    inner_funcs.function(0);
    inner_mod.section(&inner_funcs);
    let mut inner_exports = ExportSection::new();
    inner_exports.export("inner_val", ExportKind::Func, 0);
    inner_mod.section(&inner_exports);
    let mut inner_codes = wasm_encoder::CodeSection::new();
    let mut inner_body = Function::new([]);
    inner_body.instruction(&Instruction::I32Const(42));
    inner_body.instruction(&Instruction::End);
    inner_codes.function(&inner_body);
    inner_mod.section(&inner_codes);

    let mut nested_comp = Component::new();
    nested_comp.section(&ModuleSection(&inner_mod));

    let mut root_comp = Component::new();
    root_comp.section(&ModuleSection(&outer_mod));
    root_comp.section(&wasm_encoder::NestedComponentSection(&nested_comp));
    let mut comp_exports = wasm_encoder::ComponentExportSection::new();
    comp_exports.export("nested-comp", ComponentExportKind::Component, 0, None);
    root_comp.section(&comp_exports);

    root_comp.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmparser::{Validator, WasmFeatures};

    fn validate_all_features(bytes: &[u8]) {
        let mut validator = Validator::new_with_features(WasmFeatures::all());
        validator
            .validate_all(bytes)
            .expect("generated Wasm must pass wasmparser::Validator");
    }

    #[test]
    fn generated_binaries_are_deterministic_and_valid() {
        let m1 = build_single_core_module();
        let m2 = build_single_core_module();
        assert_eq!(m1, m2);
        validate_all_features(&m1);

        let c1 = build_multi_module_component();
        let c2 = build_multi_module_component();
        assert_eq!(c1, c2);
        validate_all_features(&c1);

        let n1 = build_nested_component();
        let n2 = build_nested_component();
        assert_eq!(n1, n2);
        validate_all_features(&n1);
    }
}
