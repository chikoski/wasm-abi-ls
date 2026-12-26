(module $all_entities
  (rec
    (type $pair_fn (func (param i32 i64) (result i32 i64)))
    (type $exn_fn (func (param i32)))
  )
  (type $single_fn (func (param funcref) (result externref)))

  (import "ext" "add_pair" (func $imp_pair (type $pair_fn)))
  (import "ext" "tbl" (table $imp_tbl 1 4 funcref))
  (import "ext" "mem" (memory $imp_mem 1 8))
  (import "ext" "g_imm" (global $imp_g_imm i32))
  (import "ext" "g_mut" (global $imp_g_mut (mut i64)))
  (import "ext" "err_tag" (tag $imp_tag (type $exn_fn)))

  (table $exp_tbl 2 4 funcref)
  (memory $exp_mem 1 4)
  (global $exp_g_imm i32 (i32.const 42))
  (global $exp_g_mut (mut f32) (f32.const 1.5))
  (tag $exp_tag (type $exn_fn))

  (func $compute_pair (export "compute_pair") (type $pair_fn)
    local.get 0
    local.get 1
    call $imp_pair
  )

  (func $echo_ref (export "echo_ref") (type $single_fn)
    ref.null extern
  )

  (export "tbl" (table $exp_tbl))
  (export "mem" (memory $exp_mem))
  (export "g_imm" (global $exp_g_imm))
  (export "g_mut" (global $exp_g_mut))
  (export "err_tag" (tag $exp_tag))
)
