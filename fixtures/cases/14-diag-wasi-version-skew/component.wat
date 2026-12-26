(component
  (import "wasi:io/streams@0.2.0" (instance $streams_20
    (export "write" (func (param "len" u32)))
  ))
  (import "wasi:io/streams@0.2.2" (instance $streams_22
    (export "write" (func (param "len" u32)))
  ))

  (alias export $streams_20 "write" (func $w20))
  (alias export $streams_22 "write" (func $w22))

  (core func $lower_20 (canon lower (func $w20)))
  (core func $lower_22 (canon lower (func $w22)))

  (core module $mod_a
    (import "wasi:io/streams@0.2.0" "write" (func $write (param i32)))
    (func (export "run_a")
      i32.const 1
      call $write
    )
  )

  (core module $mod_b
    (import "wasi:io/streams@0.2.2" "write" (func $write (param i32)))
    (func (export "run_b")
      i32.const 2
      call $write
    )
  )

  (core instance $a (instantiate $mod_a
    (with "wasi:io/streams@0.2.0" (instance (export "write" (func $lower_20))))
  ))
  (core instance $b (instantiate $mod_b
    (with "wasi:io/streams@0.2.2" (instance (export "write" (func $lower_22))))
  ))

  (func (export "run-a") (canon lift (core func $a "run_a")))
  (func (export "run-b") (canon lift (core func $b "run_b")))
)
