# Continuar un hilo de Codex Desktop

## Sub-features

Importación y continuación de un hilo registrado. Rechazo de escrituras ambiguas.

## How to get to it (user POV)

Registra el workspace y autoriza al menos Supervised. Sigue la [guía de importación](../../../../docs/dot-windows.md#importar-un-hilo-codex) por HTTP MCP autenticado.

## Driving it with MCP

1. `native_codex.py` usa `codex_fixture.py` como proveedor. En un ensayo real, llama a `import_session` con `agent: codex`, `workspace` y `native_session_id`. En la primera importación exige `idle`. Al repetir una importación admisible, comprueba que conserva el `session_id` y el estado (`idle` o `completed`). Comprueba los mensajes y la identidad mediante `inspect_session`. Importar puede llamar a `thread/resume`, pero nunca a `turn/start`.
2. Envía `follow_up` con `session_id`, `runtimeMode: supervised`, `prompt` y un `request_id` nuevo. Con el hilo libre, exige `delivery: started` y un solo turno en el mismo hilo. Para intervenir durante el turno sigue [Cola de mensajes](queue.md). Ante un resultado ambiguo inspecciona antes de reintentar con la misma clave.

## Gotchas

`notLoaded` no demuestra exclusividad. Ante `codex_writer_active`, `codex_thread_archived` o `codex_index_unverified`, conserva el rechazo. No borres bloqueos, desarchives ni abras un segundo escritor.
