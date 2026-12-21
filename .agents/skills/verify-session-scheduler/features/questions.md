# Responder una pregunta nativa

## Sub-features

Recuperar una pregunta de OpenCode V2, contestarla una vez y distinguirla de un permiso de herramienta. Claude usa un callback que debe seguir vivo.

## How to get to it (user POV)

En el perfil de ensayo, comprueba con `list_providers` que `opencode` indica `adapter: api-v2`, `configured: true` y `capabilities.answer: true`. El ACP heredado no sirve para este recorrido. Con nivel Supervised o superior, pide a Dot que use `delegate` con `agent: opencode`, `runtimeMode: supervised`, carpeta registrada y `request_id` único. Indica en el prompt que pregunte una vez por el color con opciones Blue y Green y devuelva la elegida. Espera [el aviso](events.md) antes de inspeccionar.

## Driving it with MCP

Deja la cola vacía hasta cotejar la respuesta: al empezar el turno siguiente se limpian `question` y `stop_reason` de la sesión.

1. `forms.py` y `windows_dot31.mjs` (en modo fixture) reinician el core con el formulario pendiente. Para la prueba real reinicia solo el core desechable sobre el mismo estado. Conserva el servicio V2. Verifica con `inspect_session` que coinciden sesión, turno, formulario y opciones. No repitas el prompt.
2. Llama a `answer_question` con `session_id`, `turn_id`, `request_id` del formulario y `answer` con la clave y el valor ofrecidos. Ejemplo real si el campo es `q0` y el valor es `Blue`: `{"q0":"Blue"}`. El fixture Node usa `{"color":"blue"}`. En la recuperación de `forms.py`, usa `{"color":"red"}` y exige que rechace `blue`. Prueba valores inválidos y duplicados en los fixtures.
3. Coteja el formulario nativo `answered`, `answered_by: Dot` en Scheduler, una sola respuesta, un solo prompt, `question.resolved` y `turn.completed` con `end_turn`. Rune ya no muestra la conversación. Coteja la autoría con `inspect_session` y comprueba en Sesiones que no queda una pregunta pendiente.
4. Para [Claude](../../../../docs/dot-windows.md#preguntas-de-claude), exige CLI autenticado y Agent SDK empaquetado. Con `cargo test --locked --offline --test claude`, verifica que sin SDK tanto iniciar como reanudar devuelve `claude_unavailable`. Con `agent: claude`, responde en vivo usando el texto de la pregunta como clave. El puente comprueba internamente el ID del resultado. En MCP verifica la misma sesión y turno, `answered_by: Dot` y la respuesta final. `tests/claude.rs` simula la expiración del callback y comprueba `unavailable`, no la caída de un proceso real.

## Gotchas

`submitted` no prueba que Claude aceptó la respuesta. Usa `respond_approval` para [permisos de herramientas](providers.md#aprobaciones) y `answer_question` solo para formularios. Los fixtures V2 no certifican un proveedor autenticado.
