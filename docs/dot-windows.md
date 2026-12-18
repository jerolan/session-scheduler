# Colaboración local con Dot en Windows

Rune usa la conexión MCP del perfil para los tres agentes. La instalación deja intacto `SessionSchedulerLocal`. Una conexión que sigue apuntando al ejecutable anterior seguirá usando su catálogo anterior. No cambies la ruta ni copies credenciales de uso habitual para probar esta versión.

## Acceso local

En el perfil elegido por `SCHEDULER_DESKTOP_PROFILE`, guarda `access.json` junto a `connection.json`. Usa una carpeta privada fuera del workspace del agente. Para dar lectura a una sola carpeta existente basta con la propiedad `workspaces`. Las operaciones se conceden por separado. Por ejemplo, este perfil permite colaborar en un único proyecto de prueba.

```json
{
  "workspaces": ["C:\\Ensayos\\Orchard"],
  "start": true,
  "continue": true,
  "answer": true
}
```

La ruta canónica debe coincidir exactamente. `start` permite iniciar e importar, `continue` permite continuar y recuperar, `answer` permite responder formularios. `cancel` y `archive` habilitan esas operaciones para sesiones ACP compatibles. Sin archivo, Rune no concede escrituras ni selecciona carpetas. El MCP de escritorio no acepta aprobar carpetas por chat. Usa reemplazo atómico del archivo para evitar lecturas parciales. Con `{"revoked":true}` se bloquean llamadas de sesión y suscripciones. El proceso retira las suscripciones en su ciclo de entrega y conserva el historial local. Para retirar también la autorización de transporte revoca el enlace en su cliente. El core no administra cuentas externas.

El registro SQLite privado guarda mensajes, respuestas, campos de formularios, configuración efectiva de Codex, identidad nativa, estado y claves de reintento de las sesiones nativas. El historial textual de ACP sigue en memoria. Los eventos firmados solo contienen identificadores y, para el cierre, motivo. Consulta el contenido mediante `inspect_session` o en Rune. Mantén el perfil fuera de Git.

## Agentes

Configura en el proceso que inicia Rune únicamente los agentes de prueba disponibles. Las variables se leen al arrancar.

- OpenCode V2 usa `SCHEDULER_DESKTOP_V2_URL` con la raíz HTTP de un servidor existente en 127.0.0.1 o [::1] y `SCHEDULER_DESKTOP_V2_PASSWORD` con su secreto local. Usa el usuario opencode. No publiques este puerto. La API 2.6.4 puede entregar solo la marca de sincronización del log. El adaptador consulta también los mensajes desde el ID enviado hasta el siguiente cierre y reconcilia los formularios de la sesión. Se admiten campos simples y multiselección. Los permisos de herramientas se muestran para resolución local. Los formularios externos, ocultos o condicionales no se contestan.
- Codex usa `SCHEDULER_DESKTOP_CODEX_COMMAND` con la ruta absoluta de codex.exe. Para adjuntar un hilo inactivo llama a `import_session` con `agent` igual a `codex`, `workspace` y `native_session_id`. Se comprueban carpeta, identidad, modelo y proveedor. La referencia para sandbox y aprobaciones es la primera respuesta nativa de reanudación. Si cambia, no se envía el turno. Las solicitudes interactivas y aprobaciones no se responden. Sin esta variable continúa disponible el adaptador ACP incluido.
- Claude Code usa `SCHEDULER_DESKTOP_CLAUDE_COMMAND` con la ruta absoluta de claude.exe. El modo de impresión utiliza una sesión con UUID y `--resume` para continuarla. Se deshabilitan las herramientas, los comandos de barra y el acceso MCP del agente. No se ofrecen adjuntar hilos ajenos, resolver preguntas interactivas ni reconciliar un envío ambiguo con otro prompt.

## Recorrido y evidencia

1. Comprueba en Diagnóstico el proceso, acceso, suscripción y agentes. Desde Dot suscribe `question.asked`, `question.resolved` y `turn.completed`. Para restringir una suscripción usa `arguments.session_id`. Verifica que el cliente se conectó al perfil correcto descubriendo `answer_question` y `confirm_event`.
2. Llama a `delegate` con `agent`, `workspace`, `prompt` y una clave única `request_id`. Reutiliza esa clave al reintentar exactamente la misma operación. Para continuar usa `follow_up` con `session_id`, `prompt` y una clave nueva. Sin clave no hay deduplicación de dos solicitudes independientes.
3. Cuando Dot reciba la pregunta, consulta la sesión. Envía `answer_question` con `session_id`, `turn_id`, el ID del formulario como `request_id` y `answer` como objeto de claves y valores. Verifica el rechazo de otro ID y de una opción inválida. Reinicia con el formulario pendiente antes de contestar. Comprueba que hay una sola respuesta y un solo turno.
4. Registra en Dot los ID observados en cada aviso automático. Tras recibirlo, llama a `confirm_event` con `session_id` y `event_id` del aviso. Doctor distingue el acuse explícito del HTTP del receptor. Se aceptan los últimos 32 eventos por suscripción activa y se conserva la confirmación mientras la suscripción exista. El acuse del cliente es una declaración de recepción. La evidencia de aceptación requiere observar el aviso automático en Dot.
5. Repite con los otros agentes y registra límites. Revoca el acceso de ensayo con entregas pendientes, comprueba el rechazo de lecturas y renovaciones y revisa el historial en Rune. Solo después de la aceptación atribuye y retira los recursos temporales.

## Prueba local sin credenciales personales

`node tests/windows_dot31.mjs <scheduler.exe>` crea un perfil temporal, simula la API V2, reinicia el core y verifica tres webhooks firmados y un acuse simulado. Añade la ruta de OpenCode como segundo argumento para usar el ejecutable real, o bien `codex <codex.exe>` o `claude <claude.exe>`. Se usan directorios temporales y un receptor loopback. Revisa el campo `status`. Un turno fallido también genera un aviso. Ninguna de estas variantes certifica recepción en Dot.
