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

## Qué se puede leer y cambiar

`version: null` significa que el adaptador no conoce la versión del binario. La versión del protocolo no identifica el binario. `evidence` distingue lo observado, lo derivado del contrato, lo negociado, lo no verificado y lo no soportado. El catálogo no certifica cada instalación local.

| Proveedor y versión | Inicio | Continuación | Lectura efectiva y cambios |
| --- | --- | --- | --- |
| Codex App Server, versión no comunicada | Configuración nativa | Mismo hilo, con identidad y último turno verificados | Modelo y esfuerzo si constan. Sin escritura. Inicio y continuidad observados en #31. |
| OpenCode API V2 y SSE, versión del binario desconocida | Configuración nativa | Misma sesión. Preguntas desde Supervised | Sin lectura fiable de opciones ni escritura. Flujo de preguntas observado en #31. |
| Claude Agent SDK, versión desconocida | Configuración nativa | Misma sesión. Preguntas solo en modo interactivo desde Supervised | Sin lectura fiable ni escritura. Contrato implementado, no verificado con cuenta real. El modo `print` no ofrece preguntas. |
| ACP local, OpenCode 2.6.4 con ACP v1 observado. ACP v2 probado con un doble | Hereda del agente o acepta `options.model` si lo ofrece | Conserva el modelo o acepta un cambio antes del siguiente prompt | Modelo actual y lista `models` si los informa. Cambio observado entre turnos. No se presupone para otro ejecutable. |

En `effective_options`, `null` indica un valor desconocido. Omitir `options` conserva la configuración, no la restablece. Ningún adaptador permite cambiar opciones durante un turno, escribir esfuerzo, perfil o modo, añadir contexto como opción ni ampliar sandbox, herramientas o aprobaciones. Una respuesta a una pregunta nativa no concede permisos de ejecución.

Para cambiar el modelo en `follow_up`, exige `capabilities.change_model: true` y elige un ID de `models`. Envía `options: {"model":"ID"}` junto con el prompt. Scheduler exige que el agente confirme el modelo antes de enviar el prompt. Al reintentar usa el mismo `request_id` y los mismos argumentos. Un cambio de modelo es otra petición.

## Cuándo detenerse

Scheduler ofrece ACP v2 y acepta un interlocutor compatible con v1. Rechaza versiones desconocidas y respuestas contradictorias. No reenvía el prompt si pierde la conexión. Solo permite continuar mientras conserva el proceso original, su ID de sesión y un cierre confirmado. Un hilo ocupado, incompleto o de dueño incierto no admite escritura. Tras reiniciar, `last_observed` identifica la última configuración conocida de una sesión ACP completada. No hay importación, reconexión, cancelación, archivo ni respuesta a preguntas por este adaptador.

## Diferencias con T3

Referencia: [T3 Code, revisión b6c2023](https://github.com/pingdotgg/t3code/tree/b6c202376d420122aedb12173e8271f2a200479f), adaptadores ACP y OpenCode, pruebas de negociación y opciones y guía de proveedores ACP. Se conservan los argumentos literales, la negociación compatible y la selección por categoría de opción. A diferencia de T3, Scheduler no instala desde un registro, no permite modelos fuera del catálogo ni ofrece terminales o cambios de política. `loadSession` prueba que el agente puede cargar un hilo, no que su propietario haya cedido la escritura.
