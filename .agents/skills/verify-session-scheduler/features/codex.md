# Continuar un hilo de Codex Desktop

## Sub-features

Importación de solo lectura, cesión para una continuación y rechazo de escrituras ambiguas.

## How to get to it (user POV)

El propietario confirma el último cierre y libera el hilo persistente. Sin exclusividad comprobada, detente. Sigue la [cesión](../../../../docs/dot-windows.md#cesión-de-un-hilo-codex) con los nueve campos originales. Usa HTTP MCP autenticado de ensayo, no stdio.

## Driving it with MCP

1. `native_codex.py` simula el proveedor. En un ensayo real, llama a `import_session` con `agent: codex`, `workspace` y `native_session_id`. En una importación nueva exige `idle`. Usa el `session_id` devuelto en `inspect_session` para cotejar `workspace`, `native_session_id` y `messages`. Comprueba el último turno en Codex: la cesión es privada. Importar puede llamar a `thread/resume`, pero no a `turn/start`. No concedas `start` ni `continue` generales.
2. El operador añade `continue_session_id` a la cesión con el ID devuelto por Scheduler. Dot llama a `follow_up` con ese `session_id`, `prompt` y un `request_id` nuevo. Comprueba un solo turno nuevo en el mismo hilo. Si el resultado es ambiguo, inspecciona antes de reintentar con la misma clave.
3. Tras el cierre retira solo esa cesión. El fixture comprueba que el reintento y la importación se rechazan. No provoques otro turno real para probar el rechazo sin permiso.

## Gotchas

`notLoaded` no demuestra exclusividad. Ante `codex_writer_active`, `codex_thread_archived` o `codex_index_unverified`, conserva el rechazo. No borres bloqueos, desarchives ni abras un segundo escritor.
