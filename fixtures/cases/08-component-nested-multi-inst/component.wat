(component
  (core module $worker
    (func (export "id") (result i32)
      i32.const 7
    )
  )

  (core instance $w1 (instantiate $worker))
  (core instance $w2 (instantiate $worker))

  (component $nested
    (core module $inner
      (func (export "answer") (result i32)
        i32.const 42
      )
    )
    (core instance $inner_inst (instantiate $inner))
    (func (export "answer") (result s32)
      (canon lift (core func $inner_inst "answer"))
    )
  )

  (instance $nested_inst (instantiate $nested))

  (func (export "first") (result s32)
    (canon lift (core func $w1 "id"))
  )
  (func (export "second") (result s32)
    (canon lift (core func $w2 "id"))
  )
  (export "nested" (instance $nested_inst))
)
