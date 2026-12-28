;; Graphite web-search plugin guest.
;;
;; The manifest declares the plugin tool descriptor and `capabilities.network`.
;; This guest only implements the isolated forwarding ABI:
;;   tool_call(bincode request) -> env.web_search(...) -> JSON result bytes.
;; The host enforces network capability, argument validation, timeout and limits.
(module
  (import "env" "web_search"
    (func $web_search (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 32)
  (func (export "alloc") (param i32) (result i32)
    i32.const 2048)
  (func (export "tool_call") (param $ptr i32) (param $len i32) (result i32)
    (local $n i32)
    (local.set $n
      (call $web_search
        (local.get $ptr)
        (local.get $len)
        (i32.const 1048576)
        (i32.const 524288)))
    (if (i32.gt_s (local.get $n) (i32.const 0))
      (then
        (memory.copy
          (local.get $ptr)
          (i32.const 1048576)
          (local.get $n))))
    (local.get $n)))
