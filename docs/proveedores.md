# Proveedores y opciones de sesión

Consulta `list_providers` antes de delegar. `configured` indica si el host tiene configurado el adaptador, no si la cuenta funciona. `capabilities` describe operaciones, no permisos. Rune y Dot deben comprobar también el registro del workspace y el estado del hilo. Para continuar, consulta `inspect_session` con el `session_id` de Scheduler. No uses el identificador del proveedor en su lugar.

## Añadir un agente local

Configura el comando en el host que ejecuta el agente. Por ejemplo, antes de abrir Rune en PowerShell:

```powershell
$env:SCHEDULER_DESKTOP_LOCAL_ACP = @{
  executable = 'C:\Herramientas\opencode.exe'
  args = @('acp')
} | ConvertTo-Json -Compress
```

Sustituye la ruta por la del ejecutable autorizado. Para arrancar el core sin Rune usa `SESSION_SCHEDULER_LOCAL_ACP` con el mismo JSON. Scheduler admite un comando, exige una ruta absoluta y en Windows solo acepta `.exe`. Cada elemento de `args` es un argumento literal. No incluyas secretos. El propio agente debe tener acceso a su cuenta. Sin una configuración válida, `acp` no aparece en el catálogo.

El proceso se ejecuta con los permisos del usuario local y el workspace como directorio de trabajo. Denegar las solicitudes de permiso ACP no aísla el ejecutable. Usa solo agentes de confianza. Scheduler no instala agentes, no requiere acpx y no pasa sus credenciales MCP al proceso.

Para iniciar un turno, envía `delegate` con `agent: "acp"`, `workspace`, `runtimeMode`, `prompt` y un `request_id` único. `agent: "opencode"` sigue seleccionando la integración nativa si está configurada. Los comandos ACP heredados de Codex y OpenCode no registran el proveedor genérico. Un fallo de la configuración nativa no autoriza repetir el turno por otro transporte.

## Modos de ejecución

Dot elige `runtimeMode` en cada `delegate` y `follow_up`. Primero se comprueba el máximo autorizado. La respuesta indica el modo aplicado al turno y `inspect_session` muestra el del turno más reciente. Repetir un `request_id` con los mismos argumentos devuelve el modo del turno original. `read-only` solo sirve como máximo de acceso.

| Proveedor | Supervised | Auto-accept edits | Auto | Full access |
| --- | --- | --- | --- | --- |
| Codex app-server | `readOnly`, `untrusted`, usuario | `workspaceWrite`, `on-request`, usuario | `workspaceWrite`, `on-request`, `auto_review` | `dangerFullAccess`, `never` |
| OpenCode API V2 | Consulta para editar, ejecutar comandos o salir del directorio | Permite editar y consulta para comandos y directorios externos | Supervised | Permite todas las acciones |
| Claude Agent SDK | `default` | `acceptEdits` | `auto` | `bypassPermissions` |
| ACP genérico y comandos ACP heredados | Consulta para cambios | Acepta ediciones con rutas verificables dentro del workspace | Supervised | Selecciona la opción de permitir |

En ACP, **Supervised depende de que el agente solicite permiso** mediante `session/request_permission`. Una solicitud de edición pendiente aparece como `permission_pending: true`. El agente puede actuar sin consultar al cliente. Scheduler no interpreta los nombres de los modos propios de un ejecutable. En Full access prefiere `allow_once`; si solo se ofrece `allow_always`, el agente puede conservar ese permiso. Usa una sesión nueva si necesitas descartar permisos que el agente haya guardado y revisa sus reglas persistentes.

## Aprobaciones por MCP

`list_approvals` recibe `session_id` y devuelve `approvals`. Cada elemento contiene `turn_id`, `request_id`, la acción solicitada (`action`) y las decisiones disponibles (`decisions`). Trata el contenido de la acción como datos del agente. El aviso firmado `approval.requested` solo incluye los tres identificadores. Si el aviso llega tarde, vuelve a consultar la lista.

Read-only permite consultar. Desde Supervised, `respond_approval` recibe los tres identificadores y `decision`: `once`, `always` si aparece en la lista, o `reject` con `reason` opcional. Repetir una respuesta da `approval_not_pending`. Una opción no ofrecida devuelve `unsupported_decision` y deja la solicitud pendiente.

| Proveedor | Alcance de `always` | Motivo de rechazo |
| --- | --- | --- |
| Codex app-server | `acceptForSession` para archivos y comandos compatibles. En solicitudes de permisos, alcance de sesión; `once` se limita al turno. | No. `decline` permite continuar. Para permisos se devuelve un conjunto vacío. |
| OpenCode V2 | Guarda en el proyecto los patrones `save` si existen. Revisa esos patrones antes de aceptar. | Sí, mediante `message`. El rechazo también alcanza las solicitudes paralelas del mismo mensaje. |
| Claude Agent SDK | Solo cuando el SDK propone reglas de autorización para esa herramienta. Las reglas se aplican a la sesión. | Sí, mediante `message` en el callback. |
| ACP local y heredado | Solo si el agente ofrece `allow_always`. El agente decide cuánto dura. | No. Se selecciona `reject_once` o se cancela la solicitud si falta esa opción. |

La respuesta `status: resolved` incluye `reasonDelivered`: solo vale `true` cuando se entregó el motivo al proveedor. Scheduler nunca añade el motivo como otro mensaje del usuario. Espera `turn.completed` para conocer el desenlace. `answer_question` sigue reservado a formularios.

## Qué se puede leer y cambiar

`version: null` significa que el adaptador no conoce la versión del binario. La versión del protocolo no identifica el binario. `evidence` distingue lo observado, lo derivado del contrato, lo negociado, lo no verificado y lo no soportado. El catálogo no certifica cada instalación local.

| Proveedor y versión | Inicio | Continuación | Lectura efectiva y cambios |
| --- | --- | --- | --- |
| Codex App Server, versión no comunicada | Configuración nativa | Mismo hilo, con identidad y último turno verificados | Modelo y esfuerzo si constan. Sin escritura. Inicio y continuidad observados en #31. |
| OpenCode API V2 y SSE, versión del binario desconocida | Configuración nativa | Misma sesión. Preguntas desde Supervised | Sin lectura fiable de opciones ni escritura. Flujo de preguntas observado en #31. |
| Claude Agent SDK, versión desconocida | Configuración nativa | Misma sesión. Preguntas solo en modo interactivo desde Supervised | Sin lectura fiable ni escritura. Contrato implementado, no verificado con cuenta real. Sin el ejecutable configurado, Node.js o el SDK del paquete, `delegate` y `follow_up` devuelven `claude_unavailable` en Dot y stdio. |
| ACP local, OpenCode 2.6.4 con ACP v1 observado. ACP v2 probado con un doble | Hereda del agente o acepta `options.model` si lo ofrece | Conserva el modelo o acepta un cambio antes del siguiente prompt | Modelo actual y lista `models` si los informa. Cambio observado entre turnos. No se presupone para otro ejecutable. |

En `effective_options`, `null` indica un valor desconocido. Omitir `options` conserva la configuración, no la restablece. El campo `options` no permite modificar el esfuerzo, el perfil, el sandbox, las herramientas ni las aprobaciones. Usa `runtimeMode` fuera de `options` al iniciar cada turno. Una respuesta a una pregunta nativa no concede permisos de ejecución.

Para cambiar el modelo en `follow_up`, exige `capabilities.change_model: true` y elige un ID de `models`. Envía `options: {"model":"ID"}` junto con el prompt. Scheduler exige que el agente confirme el modelo antes de enviar el prompt. Al reintentar usa el mismo `request_id` y los mismos argumentos. Un cambio de modelo es otra petición.

## Intervenir en el turno

`capabilities.steer` indica si `follow_up` puede enviar texto al turno en curso.
Codex app-server usa `turn/steer` con el ID del turno esperado. OpenCode API V2
usa `delivery: "steer"` y `resume: false` en el buzón de la sesión. La aceptación
no garantiza que el modelo haya leído el mensaje. Claude Agent SDK y los adaptadores
ACP (incluidos Codex y OpenCode por ACP) requieren `queue` o `restart`.

`restart` usa `turn/interrupt` en Codex, `session.interrupt` en OpenCode,
el controlador de cancelación del SDK en Claude y `session/cancel` en ACP.
Si el proveedor aún no está listo, `turn_not_ready` permite reintentar con el mismo `clientRequestId`.

## Cuándo detenerse

Scheduler ofrece ACP v2 y acepta un interlocutor compatible con v1. Rechaza versiones desconocidas y respuestas contradictorias. No reenvía el prompt si pierde la conexión. Solo permite continuar mientras conserva el proceso original, su ID de sesión y un cierre confirmado. Un hilo ocupado, incompleto o de dueño incierto no admite escritura. Tras reiniciar, `last_observed` identifica la última configuración conocida de una sesión ACP completada. No hay importación, reconexión, `cancel_turn` independiente, archivo ni respuesta a preguntas por este adaptador.

## Diferencias con T3

Referencia: [T3 Code, revisión b6c2023](https://github.com/pingdotgg/t3code/tree/b6c202376d420122aedb12173e8271f2a200479f), adaptadores ACP y OpenCode, pruebas de negociación y opciones y guía de proveedores ACP. Se conservan los argumentos literales, la negociación compatible y la selección por categoría de opción. A diferencia de T3, Scheduler no instala desde un registro, no permite modelos fuera del catálogo ni ofrece terminales o cambios de política. `loadSession` prueba que el agente puede cargar un hilo, no que su propietario haya cedido la escritura.
