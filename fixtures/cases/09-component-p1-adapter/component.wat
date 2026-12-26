(component
  (import "wasi:cli/stdout@0.2.0" (instance $stdout
    (export "write-via-stream" (func (param "data" string)))
  ))

  (alias export $stdout "write-via-stream" (func $stdout_write))

  (core module $shim
    (import "env" "stdout_write" (func $stdout_write (param i32 i32)))
    (func (export "fwd") (param i32 i32)
      local.get 0
      local.get 1
      call $stdout_write
    )
  )

  (core module $p1_adapter
    (import "env" "stdout_write" (func $stdout_write (param i32 i32)))
    (memory (export "memory") 1)

    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
      i32.const 256
    )

    (func (export "fd_write") (param i32 i32 i32 i32) (result i32)
      local.get 1
      local.get 2
      call $stdout_write
      i32.const 0
    )
  )

  (core module $user_app
    (import "wasi_snapshot_preview1" "fd_write"
      (func $fd_write (param i32 i32 i32 i32) (result i32)))
    (memory (export "memory") 1)

    (func (export "_start")
      i32.const 1
      i32.const 0
      i32.const 1
      i32.const 64
      call $fd_write
      drop
    )
  )

  (core module $canon_mem
    (memory (export "memory") 1)
    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
      i32.const 512
    )
  )

  (core instance $mem_inst (instantiate $canon_mem))
  (core func $lower_stdout (canon lower (func $stdout_write)
    (memory (core memory $mem_inst "memory"))
    (realloc (core func $mem_inst "cabi_realloc"))
    string-encoding=utf8
  ))

  (core instance $shim_inst (instantiate $shim
    (with "env" (instance (export "stdout_write" (func $lower_stdout))))
  ))

  (core instance $adapter_inst (instantiate $p1_adapter
    (with "env" (instance (export "stdout_write" (func $shim_inst "fwd"))))
  ))

  (core instance $user_inst (instantiate $user_app
    (with "wasi_snapshot_preview1" (instance (export "fd_write" (func $adapter_inst "fd_write"))))
  ))

  (func (export "run") (canon lift (core func $user_inst "_start")))
)
