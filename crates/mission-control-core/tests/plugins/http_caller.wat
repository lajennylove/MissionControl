;; A sample plugin (Task MC-T34): permission `http`. Its `activate` sends a request to
;; https://unlisted.example/ and returns the host's refusal as its own error.
(component
  (type $http-type (instance
    (type $hdr (tuple string string))
    (type $hdrs (list $hdr))
    (type $body (list u8))
    (type $obody (option $body))
    (type $req (record (field "method" string) (field "url" string) (field "headers" $hdrs) (field "body" $obody)))
    (type $resp (record (field "status" u16) (field "headers" $hdrs) (field "body" $body)))
    (export "request" (type $request (eq $req)))
    (export "response" (type $response (eq $resp)))
    (export "http-request" (func (param "req" $request) (result (result $response (error string)))))
  ))
  (import "mission-control:plugin/http@0.1.0" (instance $http (type $http-type)))
  ;; The memory and the allocator the host copies strings in with.
  (core module $libc
    (memory (export "memory") 1)
    (global $heap (mut i32) (i32.const 4096))
    (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
      (local $ptr i32)
      (local.set $ptr
        (i32.and
          (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
          (i32.sub (i32.const 0) (local.get $align))))
      (global.set $heap (i32.add (local.get $ptr) (local.get $size)))
      (if (i32.gt_u (global.get $heap) (i32.mul (memory.size) (i32.const 65536)))
        (then
          (if (i32.eq
                (memory.grow
                  (i32.shr_u
                    (i32.add
                      (i32.sub (global.get $heap) (i32.mul (memory.size) (i32.const 65536)))
                      (i32.const 65535))
                    (i32.const 16)))
                (i32.const -1))
            (then unreachable))))
      (local.get $ptr))
  )
  (core instance $libc (instantiate $libc))
  (alias core export $libc "memory" (core memory $mem))
  (alias core export $libc "cabi_realloc" (core func $realloc))

  (core func $http-request (canon lower (func $http "http-request") (memory $mem) (realloc $realloc)))

  (core module $main
    (import "libc" "memory" (memory 1))
    (import "http" "http-request" (func $http (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
    (data (i32.const 16) "GET")
    (data (i32.const 32) "https://unlisted.example/")
    (func (export "init") (result i32)
      (i32.store8 (i32.const 8) (i32.const 0))
      (i32.const 8))
    ;; `activate` sends a request to a host no manifest lists, and gives the refusal as its own.
    (func (export "activate") (result i32)
      (call $http (i32.const 16) (i32.const 3) (i32.const 32) (i32.const 25)
        (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 256))
      (if (i32.load8_u (i32.const 256))
        (then (return (call $err (i32.load (i32.const 260)) (i32.load (i32.const 264))))))
      (i32.store8 (i32.const 8) (i32.const 0))
      (i32.const 8))
    (func (export "on-action") (param i32 i32 i32 i32) (result i32)
      (i32.store8 (i32.const 8) (i32.const 0))
      (i32.const 8))
    (func (export "apply-filter") (param i32 i32 i32 i32 i32 i32) (result i32)
      unreachable)
    (func (export "deactivate") (result i32)
      (i32.store8 (i32.const 8) (i32.const 0))
      (i32.const 8))
    (func $err (param $ptr i32) (param $len i32) (result i32)
      (i32.store8 (i32.const 8) (i32.const 1))
      (i32.store (i32.const 12) (local.get $ptr))
      (i32.store (i32.const 16) (local.get $len))
      (i32.const 8))
  )
  (core instance $main (instantiate $main
    (with "libc" (instance $libc))
    (with "http" (instance (export "http-request" (func $http-request))))
  ))

  (func $init (result (result (error string)))
    (canon lift (core func $main "init") (memory $mem) (realloc $realloc)))
  (func $activate (result (result (error string)))
    (canon lift (core func $main "activate") (memory $mem) (realloc $realloc)))
  (func $deactivate (result (result (error string)))
    (canon lift (core func $main "deactivate") (memory $mem) (realloc $realloc)))
  (func $on-action (param "name" string) (param "payload-json" string) (result (result (error string)))
    (canon lift (core func $main "on-action") (memory $mem) (realloc $realloc)))
  (func $apply-filter (param "name" string) (param "value-json" string) (param "args-json" string)
    (result (result string (error string)))
    (canon lift (core func $main "apply-filter") (memory $mem) (realloc $realloc)))
  (instance $handler
    (export "init" (func $init))
    (export "activate" (func $activate))
    (export "deactivate" (func $deactivate))
    (export "on-action" (func $on-action))
    (export "apply-filter" (func $apply-filter))
  )
  (export "mission-control:plugin/handler@0.1.0" (instance $handler))
)
