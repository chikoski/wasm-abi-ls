(component
  (import "wasi-snapshot-preview1" (instance $unadapted_p1
    (export "fd-write" (func (param "fd" s32) (result s32)))
  ))

  (alias export $unadapted_p1 "fd-write" (func $raw_fd_write))
  (core func $lower_raw (canon lower (func $raw_fd_write)))

  (core module $user
    (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32) (result i32)))
    (func (export "run") (result i32)
      i32.const 1
      call $fd_write
    )
  )

  (core module $adapter_unused_1
    (func (export "fd_write") (param i32) (result i32)
      i32.const 0
    )
  )

  (core module $adapter_unused_2
    (func (export "fd_write") (param i32) (result i32)
      i32.const 0
    )
  )

  (core instance $u (instantiate $user
    (with "wasi_snapshot_preview1" (instance (export "fd_write" (func $lower_raw))))
  ))
  (core instance $a1 (instantiate $adapter_unused_1))
  (core instance $a2 (instantiate $adapter_unused_2))

  (func (export "run") (result s32) (canon lift (core func $u "run")))
)
