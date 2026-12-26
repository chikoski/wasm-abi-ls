(module $stripped_features
  (memory (export "memory") 1)

  (func (export "fill_and_simd") (result v128)
    i32.const 0
    i32.const 1
    i32.const 16
    memory.fill
    v128.const i32x4 1 2 3 4
  )
)
