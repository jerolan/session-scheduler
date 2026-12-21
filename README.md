# Session Scheduler

Todas las sesiones de Claude, tanto por Dot como por stdio, requieren el ejecutable de Claude configurado y el paquete con Node.js y Claude Agent SDK. Si faltan, `delegate` y `follow_up` devuelven `claude_unavailable`.

Consulta el [alta de Dot](desktop/README.md) y la [guía de agentes](docs/dot-windows.md) para configurar Codex, OpenCode y Claude Code en Windows. La [matriz de proveedores](docs/proveedores.md) explica qué admite cada integración y cómo añadir un agente ACP local opcional. Dot usa el mismo MCP y recibe `turn.completed` cuando Scheduler confirma el desenlace del turno.

## Acceso al entorno

Vuelve a autorizar a Dot en **Conexión**. El registro empieza vacío. En **Workspaces → Agregar**, indica el nombre y la ruta absoluta de cada carpeta. Dot consulta `list_workspaces` y usa el `path` devuelto como `workspace`. Los cambios se ven en la siguiente llamada.

Con **Full access**, Dot puede llamar a `register_workspace` con `path` (ruta absoluta de una carpeta existente) y `name` opcional. Si omite el nombre, se usa el de la carpeta. Si ya está registrada, recibe la entrada original. Para quitarla, llama a `remove_workspace` con el `path` de `list_workspaces`. Ambos cambios se reflejan en **Conexión**. Con un nivel menor, ambas herramientas devuelven `full_access_required`.

Elige el máximo al aprobar OAuth o antes de publicar Secure MCP Tunnel. Read-only es la selección inicial: permite consultar sesiones y recibir avisos, pero rechaza encargos y cambios. Los demás niveles, de menor a mayor, son Supervised, Auto-accept edits, Auto y Full access.

El acceso de Dot **No caduca** de forma predeterminada. Si eliges **30 días sin uso**, cada llamada MCP autenticada vuelve a iniciar el plazo. Renovar el token OAuth no cuenta como uso. **Conexión** muestra la fecha de vencimiento en UTC. Cuando vence, los turnos en curso terminan, la cola se pausa y se cancelan los avisos pendientes. Para volver a conectar, autoriza a Dot de nuevo. Con Secure, retira la conexión y genera otro bearer. El acceso local por stdio no caduca.

En `delegate` y `follow_up` incluye `runtimeMode`: `supervised`, `auto-accept-edits`, `auto` o `full-access`. Si falta, el core responde `runtime_mode_required`; si supera el máximo, `runtime_mode_exceeds_ceiling`. La respuesta y `inspect_session` indican el `runtimeMode` aplicado. Si el proveedor no admite el modo solicitado, se aplica `supervised`. Por ejemplo, al pedir `auto` en OpenCode, Dot recibe `"runtimeMode":"supervised"`. Consulta la [tabla de modos](docs/proveedores.md#modos-de-ejecución).

```json
{"workspace":"/home/dev/Orchard","prompt":"Revisa los cambios","runtimeMode":"supervised"}
```

**Quitar** conserva el historial y los avisos de los turnos activos. Dot puede responder una pregunta o aprobación pendiente, cancelar o archivar si el agente lo admite. Para delegar, continuar o recuperar una sesión vuelve a registrar la carpeta. Una carpeta ajena al registro devuelve `workspace_not_registered`. **Revocar** corta el acceso al entorno y conserva el registro.

### MCP local por stdio

Apunta `SESSION_SCHEDULER_STATE_DIR` al mismo directorio privado `state` del perfil de Rune. HTTP y stdio consultan su `workspaces.json` en cada operación. Configura `SESSION_SCHEDULER_RUNTIME_MODE_CEILING` antes de iniciar stdio con `read-only` o uno de los cuatro valores de `runtimeMode`. Si falta o es inválido se aplica `read-only`. Reinicia stdio para cambiar el máximo. La autorización OAuth pertenece a Dot.

## Selección de agente por MCP

La herramienta `delegate` recibe `workspace`, `runtimeMode`, `prompt` y el campo opcional
`agent`. Usa `"agent": "opencode"` para elegir OpenCode. Al enviar
`"agent": "codex"` u omitir el campo, el scheduler usa Codex CLI.
`inspect_session` incluye el agente elegido y el ID de sesión ACP cuando se
ha abierto.

Configura `SESSION_SCHEDULER_OPENCODE_COMMAND` en el proceso del scheduler
con la ruta al ejecutable de OpenCode. El scheduler le pasa el argumento
`acp` y abre la sesión en el workspace registrado. Para Codex por ACP usa `SESSION_SCHEDULER_ACP_COMMAND`.
En ACP, **Supervised depende de que el agente solicite permiso** mediante
`session/request_permission`. Usa solo ejecutables de confianza: el scheduler
no aísla el proceso ni intercepta ediciones que el agente haga por su cuenta.

## Aprobar una acción por MCP

Antes de delegar, suscribe a Dot a `approval.requested`. El aviso identifica la sesión, el turno y la solicitud. Consulta `list_approvals` con `session_id` para revisar el comando, archivo o acción y las decisiones disponibles. Desde Supervised, responde con `respond_approval` y los tres identificadores del aviso:

```json
{"session_id":"…","turn_id":"…","request_id":"…","decision":"reject","reason":"Conserva el archivo original"}
```

Usa `once` para aprobar una vez, `always` solo si se ofrece o `reject` para rechazar. `reasonDelivered` indica si el agente recibió el motivo. Consulta el [alcance de cada permiso](docs/proveedores.md#aprobaciones-por-mcp) antes de usar `always`. Las preguntas siguen usando `answer_question`.

## Importar una sesión nativa por MCP

En el MCP HTTP autenticado, llama a `import_session` con `agent` (`codex` u
`opencode`), `native_session_id` (el ID de una sesión existente) y `workspace`
(la ruta absoluta de un workspace registrado). El Scheduler devuelve el
mismo `session_id` para el mismo agente, ID nativo y workspace efectivo, incluso
después de reiniciar.

Consulta el registro con `list_sessions` e `inspect_session`. Si el Scheduler ya
conoce la sesión, conserva su estado. Antes de guardar una referencia nueva,
el Scheduler pide al proveedor evidencia de que el ID existe en el workspace.
Si el proveedor no puede verificar ambos, la importación devuelve un error.
En Codex nativo, un hilo verificado queda en `idle`. En ACP, una referencia verificada queda en `pending_confirmation` hasta comprobar el
estado de la sesión. Mientras tanto, se bloquean los envíos y la reconexión.
La importación no abre otra sesión ni envía un mensaje.

## Encargo de seguimiento por MCP

Para un encargo adicional, llama a `follow_up` con `session_id`, `runtimeMode`
y `prompt`. Usa un `clientRequestId` único por mensaje en la sesión. Si repites
el ID, recibes la respuesta original incluso si el turno ya terminó.

Consulta `capabilities.steer` en `inspect_session`. Cada envío aceptado devuelve
`session_id`, `message_id` y `delivery`. Elige `mode` según lo que quieras hacer:

- `auto` (predeterminado): si hay un turno en curso y admite la intervención con el mismo modo de ejecución, entrega el mensaje a ese turno (`steered`). En los demás casos aplica `queue`.
- `queue`: inicia un turno si la sesión está libre y la cola activa y vacía (`started`). En otro caso espera en orden de llegada (`queued`). El `message_id` será el `turn_id` del nuevo turno.
- `steer`: interviene en el turno actual (`steered`) sin cambiar su `turn_id` ni sus permisos. Requiere un turno en curso y el mismo modo efectivo. Si el adaptador no lo admite, devuelve `steer_unsupported`. Ante `steer_unconfirmed`, consulta el historial antes de decidir cómo seguir. No reenvíes el mensaje con otro ID.
- `restart`: solicita la cancelación y reserva el siguiente turno por delante de la cola (`restarted`). La respuesta incluye el `turn_id` reservado. El nuevo turno espera a que se confirme el desenlace anterior y se compruebe el acceso. Cada turno emite su propio aviso. No se puede editar ni reordenar la reserva.

En HTTP, el core conserva la cola al reiniciar. Antes de enviar el siguiente
mensaje comprueba el acceso de Dot y el registro del workspace. Si se perdió
la conexión, debe confirmar el desenlace del turno anterior sin reenviarlo.
Si no puede observar ese turno, la cola queda en `recovery_required`. En Claude, `resume` permite continuar la sesión sin repetir el turno interrumpido. ACP local pierde su conexión al reiniciar.

Para gestionar los mensajes pendientes, llama a `queue` con `session_id` y `action`:

- `list`: devuelve `messages` en orden de salida con `message_id` y `preview` (hasta 120 caracteres). Usa `limit` (1–100, por defecto 20) y pasa `next_offset` como `offset` hasta recibir `null`. Si cambia el orden, vuelve a empezar desde 0.
- `read`: devuelve el `text` completo del `message_id` indicado. Tras `promote_to_steer`, incluye `promotion` con la entrega o `steer_unconfirmed`. El recibo original sigue siendo `queued`; consulta `read` antes de decidir cómo seguir.
- `edit`: sustituye el texto de `message_id` por `text` sin cambiar el ID ni el modo de ejecución.
- `cancel`: retira `message_id` de la cola. El contador de la sesión solo incluye los mensajes pendientes.
- `reorder`: mueve `message_id` delante de `before_message_id`. Omite el destino o usa `null` para moverlo al final.
- `promote_to_steer`: entrega el `message_id` pendiente al turno en curso. Si no hay turno o el adaptador no admite `steer`, el mensaje sigue en la cola.
- `resume`: reanuda la cola pausada. Si la sesión está libre, el core intenta iniciar el primer mensaje. Sin pausa devuelve `resumed: false`. Si se perdió la sesión ACP local, devuelve `session_unavailable` y mantiene la pausa.

Consulta `queue_pause` en `inspect_session`. La pausa impide iniciar turnos desde la cola y usar `restart`. Una intervención autorizada sobre un turno en curso no reanuda la cola.

- `provider_failed`: llama a `queue` con `action: "resume"` para continuar.
- `recovery_required`: la cola continúa cuando se confirma el desenlace o al usar `resume`. El proveedor debe permitir continuar la sesión. Si la recuperación confirma un fallo, la pausa cambia a `provider_failed`.
- `access_revoked`: Rune muestra la pausa en todas las sesiones al revocar o vencer el acceso. Vuelve a autorizar a Dot. El core comprueba el modo de cada mensaje y conserva cualquier pausa del turno anterior. `resume` no concede acceso.

En HTTP, suscribe a Dot a `queue.paused` mediante `events/subscribe` con
`arguments: {}` o con `arguments.session_id` para una sesión. El webhook
incluye `session_id`, `turn_id` y `reason` (`provider_failed` o
`recovery_required`). Admite nuevos motivos. La suscripción es independiente
de `turn.completed` y `turn.recovery_required`. Sin acceso no se envían avisos.

Con `read-only` solo puedes usar `list` y `read`. Para modificar un mensaje se exige el acceso de su `follow_up`. Si el mensaje o el destino ya salió de la cola, recibes `message_not_queued` con el ID correspondiente.

`inspect_session` conserva el ID de sesión ACP y el historial de la
conversación. El estado y el resultado corresponden al turno más reciente.
En HTTP, cada `turn.completed` informa el `turn_id` de su propio turno.

## Cancelación y archivado por MCP

Llama a `cancel_turn` con el `session_id` y el `turn_id` del turno activo.
La sesión sigue visible en `list_sessions` con estado `cancelling` mientras
espera la respuesta final de ACP. El evento `turn.completed` usa el motivo
confirmado por el agente, incluido `end_turn` si el turno termina normalmente.

Cuando el turno alcance un desenlace confirmado, llama a `archive_session`
con el `session_id`. La sesión sale de `list_sessions` y sigue disponible
en `inspect_session` con `archived: true`, su historial y su desenlace. Para
una sesión de OpenCode gestionada por el Scheduler, el archivado espera el
cierre del proceso de OpenCode. Si el cierre no se confirma, la sesión sigue
visible y se puede volver a intentar el archivado.

Para ACP, el MCP HTTP conserva los metadatos del registro de sesiones en SQLite.
Tras reiniciar, la inspección conserva los identificadores y el último estado
conocido. El historial y los resultados observados durante la ejecución viven
en memoria. La cola de eventos pendientes se conserva por separado y continúa
sus reintentos con los IDs originales.

## Recuperación de un turno interrumpido

Si se pierde la respuesta del turno, el scheduler intenta cargar la sesión
ACP existente hasta tres veces, con hasta dos segundos para inicializar y cargar la sesión en cada intento.
Durante los intentos, `inspect_session` muestra `recovering` y conserva los
IDs y el historial ya observado. Si el desenlace sigue sin confirmarse, el
estado pasa a `unknown` y se registra `turn.recovery_required` con motivo
`outcome_unknown`. En HTTP, este evento tiene su propia suscripción y usa
la misma cola persistente que `turn.completed`.

Una carga válida conserva la conexión y amplía el historial observado con
las actualizaciones recuperadas que coinciden con el turno. Conserva el
orden del texto y de las actualizaciones de herramientas ya observadas.
Una carga puede omitir estados intermedios de una herramienta. El scheduler
usa el ID de la herramienta dentro del turno para incorporar los estados
recuperados compatibles. Si la carga no permite identificar el turno,
conserva el historial observado.

Si queda disponible la conexión y la sesión está sin un turno activo, una
llamada a `queue` con `action: "resume"` permite iniciar el siguiente turno con otro ID, aunque
el desenlace original siga indeterminado. En ese caso,
`inspect_session` conserva su ID en `unresolved_turn_ids` y muestra el
estado y resultado del nuevo turno en los campos habituales.

Llama a `reconnect_session` con `session_id` para reintentar el último
turno en `unknown`. Añade `turn_id` para recuperar un turno anterior
de `unresolved_turn_ids` cuando la sesión esté libre. `inspect_session`
muestra su estado, resultado y motivo de cierre en `previous_turns`,
por ID. Si el adaptador confirma su desenlace, `turn.completed` lleva
los IDs originales y el turno sale de `unresolved_turn_ids` al quedar
registrado el evento. Los campos del último turno conservan su valor.
Resuelve los turnos indeterminados antes de archivar la sesión. La
reconexión inicializa el adaptador y carga la sesión existente.

Tras reiniciar el servicio HTTP, el registro SQLite conserva los IDs,
el último estado conocido y el archivado. Usa `list_sessions` para
localizar sesiones activas e `inspect_session` para consultar sus
metadatos, incluso si están archivadas. Un turno sin desenlace confirmado
queda en `pending_confirmation` y bloquea `follow_up` y
`reconnect_session` para esa sesión. El historial y los resultados
permanecen en el agente.

ACP estándar puede recargar la conversación. Para confirmar el desenlace,
el scheduler requiere que la respuesta de `session/load` incluya
`_meta["session-scheduler/turnOutcome"]` con `sessionId`, `promptRequestId`
(el ID JSON-RPC original de `session/prompt`) y un `stopReason` terminal
reconocido. El fixture implementa esta evidencia. Un adaptador que solo
devuelve la recarga estándar deja el desenlace indeterminado.

## Reconciliar una sesión por confirmar

En el MCP HTTP autenticado, llama a `reconcile_session` con el
`session_id`. Para corregir un turno anterior que figure en
`unresolved_turn_ids`, incluye su `turn_id`. El Scheduler conserva el
estado confirmado del turno más reciente. Una sesión importada sin turno
pasa a `idle` cuando se confirma que está libre.

Al restaurar el registro, el Scheduler aprovecha primero los desenlaces
confirmados que ya constan en la cola persistente.

Las sesiones nuevas de OpenCode 1.19.6 creadas mediante MCP HTTP tienen un
proceso propietario que mantiene la conexión ACP original cuando se reinicia
solo el Scheduler. OpenCode conserva el historial en su propia base de datos
por sesión bajo el directorio de estado privado. El registro del Scheduler
conserva únicamente metadatos. El propietario registra la respuesta ACP
correlacionada con el último turno ordinario. Esa versión de OpenCode responde
al recibir la señal explícita de que la sesión está libre. La reconciliación
comprueba que el propietario sigue activo y que coinciden el ID nativo,
el workspace y el turno. La fuente registrada es `opencode_owner`.

Si el propietario terminó, el turno no produjo esa evidencia o la sesión
de OpenCode fue importada sin propietario verificado, el Scheduler conserva
el bloqueo. Detener todo el árbol de procesos también detiene al propietario.
Los comandos de barra de OpenCode conservan su flujo ACP en vivo. Reconciliar
después de un reinicio requiere evidencia de un turno ordinario.

Para un adaptador Codex con evidencia propia, la respuesta de `session/load`
debe incluir `_meta["session-scheduler/sessionState"]` con el mismo
`sessionId`, `cwd` y `status: "idle"`. El adaptador verifica el estado
actual en la instancia propietaria. Para reconciliar un turno, la respuesta
también debe incluir el `turnOutcome` correlacionado con el ID enviado
en `params._meta["session-scheduler/promptRequestId"]`. La fuente registrada
es `acp_session_load`.

`inspect_session` incluye la fuente, el turno y la fecha de la observación.
Reconciliar no envía prompts ni emite eventos. `follow_up` vuelve a verificar
la evidencia, comprueba que el workspace siga registrado y rechaza una
observación que contradiga el último desenlace confirmado. El turno nuevo
tiene su propio evento de finalización.

## Registro local en Codex Desktop

En Windows, usa el arranque de desarrollo existente. El scheduler escucha por
Streamable HTTP en `http://127.0.0.1:<puerto>/mcp`, requiere un bearer y usa un
directorio de estado local con acceso restringido a su propietario.

En la configuración local de Codex, registra `[mcp_servers.session_scheduler]`
con esa URL, un `http_headers_helper` que obtenga el bearer del almacén de
credenciales y `default_tools_approval_mode = "prompt"`. En Codex Desktop
comprueba que aparecen las herramientas y ejecuta la consulta de solo lectura
`list_sessions`. Una lista vacía es un resultado válido.
[Configuración local y estado en Windows](docs/diseno-inicial.md#primera-validación-de-la-integración)

## Registro de la MCP App en ChatGPT y Dot

El registro local configura el cliente Codex Desktop. Para que Dot pueda
suscribirse a MCP Events, registra la MCP App en el workspace de ChatGPT
correspondiente y habilítala para el Dot de la cuenta conectada. Hay dos rutas
de entrada a `/mcp`.

- **Secure MCP Tunnel.** Asocia el túnel con el workspace de ChatGPT y la
  organización de Platform adecuados. Confirma permisos de uso y, si hace
  falta crear o administrar el túnel, de gestión. El cliente del túnel necesita
  su credencial de ejecución y acceso al servidor local. Conserva la
  autenticación del scheduler. [Secure MCP Tunnel](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels)
- **HTTPS alcanzable desde ChatGPT.** La URL debe llegar a `/mcp` con un
  certificado confiable para ChatGPT y autenticación compatible. Usa OpenTunnel integrado o un dominio estable propio. La confianza de Windows
  en un certificado autofirmado solo cubre a los clientes que usan esa
  configuración local. [Issue #10](https://github.com/jerolan/session-scheduler/issues/10)

En ambas rutas registra evidencia por separado para el acceso de la app, el
challenge firmado que el scheduler envía al callback HTTPS y la entrega de
`turn.completed` tras un turno real autorizado. La reacción de Dot completa la
verificación de extremo a extremo. [MCP Events](https://developers.openai.com/plugins/build/mcp-events)

## Verificación

Usa [`verify-session-scheduler`](.agents/skills/verify-session-scheduler/SKILL.md)
para revisar el entorno sin cambios, ejecutar las pruebas existentes y, con
autorización, comprobar la suscripción y la entrega a Dot.

Para verificar OpenCode desde Windows, ejecuta la prueba con el binario de
desarrollo del scheduler y un perfil temporal de OpenCode con permisos
limitados al encargo de lectura. El receptor de loopback verifica el
challenge y la firma, y coteja los IDs de `turn.completed` con MCP.

```powershell
pwsh -NoProfile -File tests/windows_private_events_smoke.ps1 `
  -SchedulerExe $schedulerExe -OpenCodeExe $openCodeExe `
  -ProxyWorkspace $proxyWorkspace -ReadOnlyPrompt $prompt `
  -ExpectedOutput $expectedOutput
```

Para verificar la reconciliación del propietario de OpenCode 1.19.6, ejecuta
la prueba aislada en Windows con Node.js y los binarios de desarrollo:

```powershell
node tests/opencode_owner_windows.cjs $schedulerExe $openCodeExe
```

La prueba conserva el mismo puerto MCP y estado al reiniciar solo el Scheduler.
Abre dos sesiones de OpenCode con un modelo HTTP de prueba en loopback. Deja
una ocupada mientras reconcilia la otra y comprueba el mismo ID nativo, los
envíos bloqueados y una única entrega firmada del turno nuevo.
