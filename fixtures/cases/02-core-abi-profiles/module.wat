(module $mixed_abi_profiles
  (import "wasi_snapshot_preview1" "fd_write"
    (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "env" "emscripten_notify_memory_growth"
    (func $em_notify (param i32)))

  (memory (export "memory") 1)

  (func (export "_start")
    nop
  )

  (func (export "__wasm_call_ctors")
    nop
  )

  (func (export "__wbindgen_malloc") (param i32 i32) (result i32)
    i32.const 0
  )

  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    i32.const 0
  )
)
