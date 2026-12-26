(component
  (import "acme:math/ops@0.1.0" (instance $ops
    (export "add" (func (param "a" s32) (param "b" s32) (result s32)))
  ))
  (alias export $ops "add" (func $ops_add))
  (core func $lower_add (canon lower (func $ops_add)))

  (core module $app
    (import "acme:math/ops@0.1.0" "add" (func $add (param i32 i32) (result i32)))
    (func (export "run") (result i32)
      i32.const 20
      i32.const 22
      call $add
    )
  )
  (core instance $a (instantiate $app
    (with "acme:math/ops@0.1.0" (instance
      (export "add" (func $lower_add))
    ))
  ))
  (func $run (result s32)
    (canon lift (core func $a "run"))
  )
  (instance $run_inst (export "run" (func $run)))
  (export "acme:app/run@0.1.0" (instance $run_inst))
)
