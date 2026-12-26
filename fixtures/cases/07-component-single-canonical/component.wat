(component
  (import "acme:demo/log" (instance $log
    (export "write" (func (param "msg" string)))
  ))

  (alias export $log "write" (func $log_write))

  (core module $m
    (import "env" "log_write" (func $log_write (param i32 i32)))
    (import "env" "res_new" (func $res_new (param i32) (result i32)))
    (import "env" "res_drop" (func $res_drop (param i32)))
    (import "env" "res_rep" (func $res_rep (param i32) (result i32)))

    (memory (export "memory") 1)

    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
      i32.const 1024
    )

    (func (export "greet") (param i32 i32) (result i32)
      local.get 0
      local.get 1
      call $log_write
      i32.const 2048
    )

    (func (export "cabi_post_greet") (param i32)
      nop
    )

    (func (export "make_handle") (param i32) (result i32)
      local.get 0
      call $res_new
    )

    (func (export "drop_handle") (param i32)
      local.get 0
      call $res_drop
    )

    (func (export "read_handle") (param i32) (result i32)
      local.get 0
      call $res_rep
    )
  )

  (core module $mem_holder
    (memory (export "memory") 1)
    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
      i32.const 512
    )
  )
  (core instance $mem_inst (instantiate $mem_holder))
  (core func $lower_log (canon lower (func $log_write)
    (memory (core memory $mem_inst "memory"))
    (realloc (core func $mem_inst "cabi_realloc"))
    string-encoding=utf8
  ))

  (type $handle_t (resource (rep i32)))
  (core func $res_new (canon resource.new $handle_t))
  (core func $res_drop (canon resource.drop $handle_t))
  (core func $res_rep (canon resource.rep $handle_t))

  (core instance $inst (instantiate $m
    (with "env" (instance
      (export "log_write" (func $lower_log))
      (export "res_new" (func $res_new))
      (export "res_drop" (func $res_drop))
      (export "res_rep" (func $res_rep))
    ))
  ))

  (func $greet (param "name" string) (result string)
    (canon lift (core func $inst "greet")
      (memory (core memory $inst "memory"))
      (realloc (core func $inst "cabi_realloc"))
      (post-return (core func $inst "cabi_post_greet"))
      string-encoding=utf8
    )
  )

  (instance $greeter (export "greet" (func $greet)))
  (export "acme:demo/greeter" (instance $greeter))
)
