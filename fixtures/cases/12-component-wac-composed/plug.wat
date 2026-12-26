(component
  (core module $math
    (func (export "add") (param i32 i32) (result i32)
      local.get 0
      local.get 1
      i32.add
    )
  )
  (core instance $m (instantiate $math))
  (func $add (param "a" s32) (param "b" s32) (result s32)
    (canon lift (core func $m "add"))
  )
  (instance $ops (export "add" (func $add)))
  (export "acme:math/ops@0.1.0" (instance $ops))
)
