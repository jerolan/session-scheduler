# Cola de mensajes por sesión

Usa HTTP MCP con un workspace registrado, al menos Supervised y un turno de ensayo que puedas mantener activo. En `inspect_session` revisa `queue_pause` y `capabilities.steer`. Para cada `follow_up` envía `session_id`, `prompt`, `runtimeMode: supervised` y un `clientRequestId` nuevo. Repite la misma solicitud con la misma clave: exige el recibo original, incluso después del despacho.

## Esperar y modificar

1. En `http_events.py`, con A en curso, envía B, C y D con `mode: queue`. Exige `delivery: queued` y guarda cada `message_id`. En una sesión libre sin pendientes ni pausa, espera `started` y `message_id` igual a `turn_id`.
2. Llama a `queue` con `session_id` y `action: list`. Compara `messages` con el orden de envío; pasa `next_offset` como `offset` hasta que sea nulo. Con `action: read` y `message_id`, compara `text` completo con la vista previa. Read-only permite ambas consultas y rechaza los cambios con `read_only`.
3. Con permiso para el modo del mensaje, usa su `message_id`: `edit` con otro `text` para B, `cancel` para C y `reorder` para D con `before_message_id` de B. Sin ese destino se mueve al final. Libera A. Comprueba en el registro del doble un solo inicio de D y después uno de B editado, cada uno con su ID como `turn_id`. C no llega al proveedor.
4. En otro ensayo reinicia el core sobre el mismo estado HTTP con trabajo pendiente. Comprueba que conserva el orden y espera la confirmación del turno anterior sin repetirlo. El core vuelve a comprobar acceso y workspace antes de iniciar cada turno. En Rune actualiza Sesiones: `N en cola` cuenta solo pendientes; durante una pausa busca `N en cola · pausada · <motivo>`.

## Salida de la app

En `http_events.py` revisa `test_quit_*`. El escritorio solicita la pausa mediante `POST /quit` en el lector local con credencial propia, sin `Origin`. Cada consulta vuelve a solicitar la pausa: úsala solo en el ensayo de salida.

Con A en curso, comprueba `queue_pause: app_exiting`. Un nuevo `delegate` devuelve `app_exiting`. Un `follow_up` autorizado con B en esa sesión queda en cola incluso con `restart`, `steer` o `auto`: exige `queued` y el mismo recibo al repetirlo. No se permite reanudar ni promover. Comprueba que A termina y B espera incluso tras reiniciar solo el core. Al arrancar el escritorio se retira esa pausa y B puede salir una vez. Si A falló, vuelve a aparecer `provider_failed` y B sigue pendiente.

## Intervenir durante otro turno

- `mode: auto` (predeterminado) intenta intervenir si el turno es compatible y coincide el modo de ejecución. Comprueba en `native_codex.py` que un inicio lento puede dar `queued`. Para exigir el turno actual usa `mode: steer`: con Codex nativo u OpenCode V2 (Rune) espera `steered` y el mismo `turn_id`. Claude SDK y ACP genérico carecen de esta capacidad (`providers.py`).
- Para incorporar B al turno activo usa `queue` con `action: promote_to_steer` y su `message_id`. Comprueba que sale de la lista y conserva el ID. Si recibes `steer_unconfirmed`, consulta `promotion` con `read` antes de decidir cómo proceder. Evita duplicar el mensaje: el recibo inicial sigue indicando `queued`.
- Con `mode: restart`, comprueba en `forms.py` y `http_events.py` que `restarted` reserva el siguiente turno al frente y solicita interrumpir el actual. Coteja ambos cierres por sus respectivos IDs.

## Resolver una pausa

Contrasta `queue_pause` con el [aviso de pausa](events.md#pausa-de-la-cola) cuando corresponda:

- `provider_failed`: corrige la causa y llama a `queue` con `session_id` y `action: resume`. Exige `resumed: true` y comprueba el despacho.
- `recovery_required`: intenta confirmar el desenlace. Si queda incierto, reanuda manualmente solo con autorización y si la sesión lo permite. En `providers.py`, ACP local pierde el control al reiniciar: `resume` devuelve `session_unavailable` y `list` conserva el pendiente.
- `access_revoked`: comprueba el motivo en la lectura local `/sessions` tras revocación o vencimiento. Para continuar hace falta una nueva autorización suficiente. Comprueba el despacho tras restablecerla; `resume` no concede acceso.
