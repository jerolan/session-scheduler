# Responder una pregunta nativa

## Sub-features

Recuperar una pregunta de OpenCode V2, contestarla una vez y distinguirla de un permiso de herramienta. Claude usa un callback que debe seguir vivo.

## How to get to it (user POV)

Con un perfil de ensayo y `start` y `answer` concedidos, pide a Dot que use `delegate` con `agent: opencode`, carpeta exacta y `request_id` único. Indica en el prompt que pregunte una vez por el color con opciones Blue y Green y devuelva la elegida. Espera [el aviso](events.md) antes de inspeccionar.

## Driving it with MCP

1. `forms.py` y `windows_dot31.mjs` reinician el core con el formulario pendiente. Para la prueba real reinicia solo el core desechable sobre el mismo estado. Conserva el servicio V2. Verifica con `inspect_session` que coinciden sesión, turno, formulario y opciones. No repitas el prompt.
2. Llama a `answer_question` con `session_id`, `turn_id`, `request_id` del formulario y `answer` con la clave y el valor ofrecidos. Ejemplo real si el campo es `q0` y el valor es `Blue`: `{"q0":"Blue"}`. El fixture Node usa `{"color":"blue"}`. Prueba valores inválidos y duplicados en los fixtures.
3. Coteja el formulario nativo `answered`, `answered_by: Dot` en Scheduler, una sola respuesta, un solo prompt, `question.resolved` y `turn.completed` con `end_turn`. En Rune revisa la pregunta y la autoría en Historial.
4. Para [Claude](../../../../docs/dot-windows.md#preguntas-de-claude), exige CLI autenticado y SDK de ensayo. Con `agent: claude`, responde en vivo usando el texto de la pregunta como clave. Verifica el resultado de la herramienta con el mismo ID. En un ensayo separado, la pérdida del proceso deja la pregunta `unavailable` sin repetir el prompt.

## Gotchas

`submitted` no prueba que Claude aceptó la respuesta. No conviertas permisos de herramientas en formularios. Los fixtures V2 no certifican un proveedor autenticado ni resuelven [#35](https://github.com/jerolan/session-scheduler/issues/35).
