# Pool de tareas

## Hechas

- R1 a R7 del plan de entropía, ver `PROGRESS.md`.

## Pendientes

- `wire::ServerEventKind` lleva inline los campos que `wire::payload` declara como structs
  (`SessionStats`, `ChildSessionStarted`, `ChildSessionUpdated`, `DelegatorStateChanged`): una
  segunda representación del mismo evento. Convergerlas cambia la forma serializada del enum y
  necesita migrar `raep`, `client` y `tui` en un solo commit grande.
- `wire::JobInfo`, `wire::resource::JobSummary` y `wire::payload::JobEntry` describen un job con
  campos solapados; falta decidir cuál es el canónico.
- `client::api::types` aún declara `PinRequest`, que `remote/turns.rs` repite.

## Esperando decisión

- Fusionar `wire::Modality` con `norte::Modality`.
- Renombrar variantes ya serializadas (`File` vs `Document`).
- Reorganizar directorios de `tui` y `service`.
