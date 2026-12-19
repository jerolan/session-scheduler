# Conservar los eventos pendientes de entrega

Dot puede estar temporalmente inaccesible cuando termina un turno. Session Scheduler registra el evento pendiente junto con el desenlace del turno antes del primer intento y conserva lo necesario para reintentar después de un reinicio. Cada reintento reutiliza el mismo ID para que el receptor reconozca entregas repetidas.

Si el almacenamiento falla para un turno con suscripciones vigentes, el
scheduler registra el error y muestra `completion_pending`. La sesión queda
indisponible para seguimiento mientras el worker reintenta guardar el mismo
evento. Al confirmar la escritura, el scheduler publica el desenlace y habilita
la entrega. Si el proceso se detiene antes de guardar el evento, la recuperación
al reiniciar solo puede leer los eventos que quedaron en disco. Los turnos sin
suscripciones vigentes se finalizan sin una escritura en la cola.

## Reintentos de preguntas y confirmación

La entrega admite varios intentos del mismo evento. Si el proceso se detiene
después de enviar la pregunta y antes de guardar la aceptación HTTP, el receptor
puede recibir otra vez el mismo `webhook-id` y cuerpo. Para presentar un solo
aviso debe reconocer ese ID incluso tras un reinicio. Con la misma suscripción,
el emisor guarda `delivered_questions` antes de retirar la pregunta de la cola.
En acceso limitado también registra el par de sesión y evento en `accepted`.
La llamada posterior a `confirm_event` consume ese par. Ni el POST ni la prueba
local de confirmación demuestran que Dot haya mostrado un aviso.

Para reproducir ambos cortes, ejecutar `node tests/windows_dot31.mjs target/debug/session-scheduler`
tras `cargo build --locked`, sin indicar proveedor. El receptor retiene la primera
respuesta HTTP. La prueba detiene el core y coteja la cola con el POST. Tras el
primer reinicio exige el mismo ID y cuerpo, espera el recibo en disco y la cola
vacía y vuelve a reiniciar con la pregunta pendiente de respuesta. Solo admite
entonces una resolución y un cierre. Comprueba por separado que en el historial
haya una pregunta y una respuesta para la misma solicitud y turno.
