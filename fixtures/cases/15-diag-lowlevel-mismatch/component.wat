(component
  (core module $mod_unshared
    (memory (export "memory") 1 4)
    (func (export "ping") (result i32)
      i32.const 1
    )
  )

  (core module $mod_shared_simd
    (memory (export "memory") 1 4 shared)
    (func (export "simd_op") (result i32)
      v128.const i32x4 1 2 3 4
      i32x4.extract_lane 0
    )
  )

  (core instance $m0 (instantiate $mod_unshared))
  (core instance $m1 (instantiate $mod_shared_simd))

  (func (export "ping") (result s32) (canon lift (core func $m0 "ping")))
  (func (export "simd-op") (result s32) (canon lift (core func $m1 "simd_op")))
)
