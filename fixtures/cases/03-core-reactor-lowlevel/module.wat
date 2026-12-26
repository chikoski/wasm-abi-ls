(module $reactor_lowlevel
  (memory $mem32 (export "memory") 1 4)
  (memory $mem64 (export "memory64") i64 1 2)

  (table (export "__indirect_function_table") 4 funcref)

  (global (export "__stack_pointer") (mut i32) (i32.const 65536))
  (global (export "__data_end") i32 (i32.const 1024))
  (global (export "__heap_base") i32 (i32.const 2048))

  (func (export "_initialize")
    i32.const 0
    i32.const 0
    i32.const 16
    memory.fill $mem32
  )

  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    i32.const 2048
  )

  (func (export "simd_zero") (result v128)
    v128.const i32x4 0 0 0 0
  )
)
