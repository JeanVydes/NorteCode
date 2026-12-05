# Progreso de la reducción de entropía

Worktree: `NorteCode-entropy`, rama `cleanup/entropy`, sobre `ef5c83a`.

| Ronda | Estado | Commit | Qué quedó |
|---|---|---|---|
| R1 borrado puro | hecho | `2a099b8` | fuera las copias no declaradas de `Store`/`BlobStore`, el `SubagentArgs` sin llamadores y `summary_spec` |
| R2 roles e historial | hecho | `859b28b` | un `MessageRole` con `history_label`/`history_item`, un `TextRole` para los tres roles portables; `HistorySpeaker` eliminado |
| R3 cuerpos de request | hecho | `aabd7b0` | `JobListRequest`, `HistoryGetRequest`, `ExportRequest`, `ForkRequest`, `RewindRequest`, `SessionCompactRequest` viven en `wire` y cliente y host los importan |
| R4 modalidad y todo | hecho | `61d395a` | un `Modality` dentro de `wire`; `TodoStatus`/`TodoInfo` solo en `wire`, sin conversión manual |
| R5 payloads | hecho | `27e2b6e` | `McpListData`, `ReasoningDowngraded`, `UploadReceipt`, `ReadinessLimits` declarados una vez |
| R6 utilidades | hecho | `7412f6c` | un `escape`, un `now_millis` (`protocol::time`), un `atomic_write_with`; `clip` de subagentes renombrado a `clip_chars` |
| R7 anti-regresión | hecho | | lista compartida de comandos integrados (`wire::builtin`) leída por la interfaz y por el registro de plugins, con tests de contrato |

Cada ronda terminó con `cargo test --workspace` y `cargo clippy --workspace --all-targets` en verde.
