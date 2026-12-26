(component
  (core module $m
    (memory (export "memory") 1)
    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
      i32.const 1024
    )
    (func (export "greet") (result i32)
      i32.const 0
    )
  )
  (core instance $inst (instantiate $m))
  (func (export "greet") (result string)
    (canon lift (core func $inst "greet")
      (memory (core memory $inst "memory"))
      (realloc (core func $inst "cabi_realloc"))
      string-encoding=utf8
    )
  )
)
