# Pool de tareas

## Hechas

- (ninguna aún)

## Pendientes

- R1: borrar `agent/src/runtime/store.rs`, `agent/src/runtime/memory.rs`,
  `protocol/src/tools/todo.rs::SubagentArgs`, `agent/src/service/plans.rs::summary_spec`.
- R2: un `MessageRole`, un `HistoryItemKind`, un `TextRole`; borrar `HistorySpeaker` y los roles
  portables repetidos.
- R3: `ForkInclude`, `ExportInclude`, `RewindWorkspace`, `CompactStrategy` y los cuerpos de request
  al `wire`.
- R4: un `Modality` dentro de `wire`; `TodoStatus` solo en `wire`.
- R5: un payload por evento.
- R6: `escape`, `read_limited`, `now_millis`, `atomic_write` únicas.
- R7: test de contrato de unicidad y de dirección de dependencias; lista de comandos compartida.

## Esperando decisión

- Fusionar `wire::Modality` con `norte::Modality`.
- Renombrar variantes ya serializadas (`File` vs `Document`).
- Reorganizar directorios de `tui` y `service`.
