# Avisos automáticos y acuse en Rune

## Sub-features

Suscripción, challenge, entrega firmada, reintento tras reinicio y confirmación explícita.

## How to get to it (user POV)

Desde la app de ensayo habilitada en Dot, consulta `events/list`. Ese catálogo muestra tipos de evento. Identifica las suscripciones existentes en el cliente y consérvalas. Para [aprobaciones](providers.md#aprobaciones) suscribe `approval.requested` y `turn.completed`. Coteja los tres identificadores del primer aviso con `list_approvals`. Para el ensayo `pong` de [ACP local](providers.md) suscribe solo `turn.completed` y pasa al acuse del paso 4 cuando llegue el aviso. Para una pregunta nativa, con permiso, suscribe `question.asked`, `question.resolved` y `turn.completed` antes de delegar. Para una sesión ya conocida limita el alcance con `arguments.session_id`.

## Pausa de la cola

En `http_events.py`, comprueba `test_pause_notice`. Para el ensayo en Dot suscribe `queue.paused` por separado antes de provocar un fallo controlado con un mensaje en espera. Compara `session_id`, `turn_id` y `reason: provider_failed` con la [cola](queue.md). Si suscribiste también `turn.completed`, exige otro `eventId` para el cierre con `reason: failed`. Una pausa por desenlace incierto lleva `recovery_required`. Solo el acuse de finalización actualiza el recibo de Rune.

## Entrega al salir

**Salir** espera el primer intento de entrega de `turn.completed` o `turn.recovery_required`, sin exigir `confirm_event`. En `http_events.py`, `test_quit_waits_for_signed_completion_delivery` mantiene el contador en uno mientras el receptor retiene la respuesta. En `test_quit_retries_transient_completion_on_reopen`, un 503 permite llegar a cero. Al reabrir, exige 200 con firma válida, mismo `eventId`, suscripción y contenido.

## Driving it with MCP Events

1. Registra cuenta, alcance, ID y `refreshBefore` por suscripción. Distingue challenge HTTPS firmado y devuelto, validación previa en caché y challenge no observado. Renovar la misma combinación puede alterar una suscripción existente.
2. En modo fixture, `windows_dot31.mjs` corta la primera entrega antes del 2xx. En el log deben aparecer dos intentos de `question.asked` con el mismo `eventId`, una resolución y un cierre. Son tres eventos distintos. El receptor verifica firmas. El lector local no tiene `confirmed_event` hasta el acuse simulado. Después coteja `receipt` con `session_id`, `turn_id` y `event_id` del cierre.
3. En Dot usa el [recorrido de pregunta](questions.md). Exige avisos espontáneos, no respuestas a consultas. Coteja sesión y turno en los tres, `request_id` en ambos avisos de pregunta y `reason: end_turn` al cerrar. Para un encargo simple autorizado pide `pong` y comprueba si Dot lo comunica sin otro mensaje. Un fallo confirmado requiere otro ensayo autorizado con `reason: failed`.
4. Solo después de observar el cierre, Dot llama a `confirm_event` con `session_id` y `event_id` igual al `eventId` recibido. Exige `confirmed: true`. Antes de retirar la suscripción, abre **Diagnóstico → Detalle → Entrega de eventos**. Comprueba el ID exacto en **Último aviso confirmado en Dot**. Coteja **Sesión**, **Turno** y **Evento** con el aviso recibido: el último acuse del equipo puede pertenecer a otra autorización.

## Gotchas

Un HTTP 2xx acredita aceptación del callback, no reacción de Dot. Cada suscripción activa conserva hasta 32 entregas aceptadas pendientes de acuse. Confirmar consume el ID: repetirlo devuelve `confirmed: false` con `isError: true`. `turn.recovery_required` no confirma un cierre. Si falta un aviso, separa DNS/TLS, challenge, entrega, reacción y acuse.
