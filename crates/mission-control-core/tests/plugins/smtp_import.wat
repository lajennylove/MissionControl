;; A sample plugin (Task MC-T49): imports the `smtp` interface. Without the `smtp` permission the
;; host refuses it at load, naming the import, before it links the interface's types.
(component
  (type $smtp-type (instance))
  (import "mission-control:plugin/smtp@0.1.0" (instance $smtp (type $smtp-type)))
)
