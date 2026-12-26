(component
  (core module $utf8_bad_realloc
    (memory (export "memory") 1)
    ;; Invalid cabi_realloc signature: missing alignment/old_size params
    (func (export "cabi_realloc") (param i32 i32) (result i32)
      i32.const 1024
    )
    ;; Valid allocator used by canon lift itself so binary remains valid
    (func (export "real_realloc") (param i32 i32 i32 i32) (result i32)
      i32.const 2048
    )
    ;; Orphan cabi_post_* export not referenced by any canon lift
    (func (export "cabi_post_orphan") (param i32)
      nop
    )
    (func (export "hello_utf8") (result i32)
      i32.const 0
    )
  )

  (core module $utf16_mod
    (memory (export "memory") 1)
    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
      i32.const 1024
    )
    (func (export "hello_utf16") (result i32)
      i32.const 0
    )
  )

  (core instance $m0 (instantiate $utf8_bad_realloc))
  (core instance $m1 (instantiate $utf16_mod))

  (func (export "hello-utf8") (result string)
    (canon lift (core func $m0 "hello_utf8")
      (memory (core memory $m0 "memory"))
      (realloc (core func $m0 "real_realloc"))
      string-encoding=utf8
    )
  )

  (func (export "hello-utf16") (result string)
    (canon lift (core func $m1 "hello_utf16")
      (memory (core memory $m1 "memory"))
      (realloc (core func $m1 "cabi_realloc"))
      string-encoding=utf16
    )
  )
)
