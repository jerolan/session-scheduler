# Colaboración local con Dot en Windows

Session Scheduler usa la conexión MCP del perfil para los tres agentes. La instalación deja intacto `SessionSchedulerLocal`. Una conexión que sigue apuntando al ejecutable anterior seguirá usando su catálogo anterior. No cambies la ruta ni copies credenciales de uso habitual para probar esta versión.

## Acceso local

Usa [Conexiones](../desktop/README.md) para guardar el alcance. El siguiente ejemplo describe la política del core para ensayos locales. No reemplaces el `access.json` de una conexión activa. Usa una carpeta privada fuera del workspace del agente. Para dar lectura a una sola carpeta existente basta con la propiedad `workspaces`. Las operaciones se conceden por separado. Por ejemplo, este perfil permite colaborar en un único proyecto de prueba.

```json
{
  "workspaces": ["C:\\Ensayos\\Orchard"],
  "start": true,
  "continue": true,
  "answer": true
}
```

La ruta canónica debe coincidir exactamente. `start` permite iniciar e importar por las vías generales, `continue` permite continuar y recuperar. Los hilos Codex importados requieren la cesión específica descrita abajo. El permiso `answer` permite responder formularios. `cancel` y `archive` habilitan esas operaciones para sesiones ACP compatibles. Sin archivo, Session Scheduler no concede escrituras ni selecciona carpetas. El MCP de escritorio no acepta aprobar carpetas por chat. Usa reemplazo atómico del archivo para evitar lecturas parciales. Con `{"revoked":true}` se bloquean llamadas de sesión y suscripciones. El proceso retira las suscripciones en su ciclo de entrega y conserva el historial local. Para retirar también la autorización de transporte revoca el enlace en su cliente. El core no administra cuentas externas.

El registro SQLite privado guarda mensajes, respuestas, campos de formularios, configuración efectiva de Codex, identidad nativa, estado y claves de reintento de las sesiones nativas. El historial textual de ACP sigue en memoria. Los eventos firmados solo contienen identificadores y, para el cierre, motivo. Consulta el contenido mediante `inspect_session` o en Session Scheduler. Mantén el perfil fuera de Git.

## Agentes

Configura en el proceso que inicia Session Scheduler únicamente los agentes de prueba disponibles. Las variables se leen al arrancar.

- OpenCode V2 usa `SCHEDULER_DESKTOP_V2_URL` con la raíz HTTP de un servidor existente en 127.0.0.1 o [::1] y `SCHEDULER_DESKTOP_V2_PASSWORD` con su secreto local. Usa el usuario opencode. No publiques este puerto. La API 2.6.4 puede entregar solo la marca de sincronización del log. El adaptador consulta también los mensajes desde el ID enviado hasta el siguiente cierre y reconcilia los formularios de la sesión. Se admiten campos simples y multiselección. Los permisos de herramientas se muestran para resolución local. Los formularios externos, ocultos o condicionales no se contestan.
- Codex usa `SCHEDULER_DESKTOP_CODEX_COMMAND` con la ruta absoluta de codex.exe. Para adjuntar un hilo existente sigue el procedimiento de cesión de abajo. Se comprueban carpeta, identidad, modelo y proveedor. La referencia es la configuración original registrada por el propietario antes de ceder el hilo. Se coteja en la importación y antes de enviar. Las solicitudes interactivas y aprobaciones no se responden. El adaptador ACP incluido sigue disponible para sesiones propias. Con acceso limitado, una importación de Codex requiere el CLI nativo.
- Claude Code usa `SCHEDULER_DESKTOP_CLAUDE_COMMAND` con la ruta absoluta de claude.exe. El paquete incluye el Agent SDK de TypeScript. El core sin SDK conserva el modo de impresión sin preguntas. No se pueden adjuntar hilos ajenos.

### Cesión de un hilo Codex

1. El propietario actual debe confirmar el cierre del último turno y dejar de controlar el hilo. Si no puede garantizarse la exclusividad, detente. Un lector secundario de [Codex 0.171.0](https://github.com/openai/codex/blob/rust-v0.171.0/codex-rs/app-server/src/request_processors/thread_processor.rs#L6559-L6573) puede mostrar `notLoaded` e `interrupted` mientras otro proceso sigue trabajando.
   Comprueba además que Codex no haya archivado el hilo. En [Codex 0.171.0](https://github.com/openai/codex/blob/rust-v0.171.0/codex-rs/app-server/src/request_processors/thread_processor.rs#L5184-L5247), un hilo archivado conserva el historial legible pero no admite reanudación. Antes de cada `thread/resume`, Scheduler consulta `thread/list` en el índice de la cuenta actual con la carpeta y el ID exactos. Si el hilo solo figura entre los archivados, devuelve `codex_thread_archived`. Un índice ausente, ambiguo o incompatible devuelve `codex_index_unverified`. En ambos casos se detiene. La cesión no concede permiso para desarchivar. Solo el titular puede decidir si restaura ese hilo en Codex y vuelve a comprobar el cierre y la exclusividad.

   Un hilo puede estar cerrado y sin archivar mientras otro proceso conserva el [bloqueo de escritura de Codex](https://github.com/openai/codex/blob/rust-v0.171.0/codex-rs/rollout/src/writer_lock.rs#L63-L94). Si la reanudación devuelve el conflicto de escritor para el ID exacto, Scheduler responde `codex_writer_active` y detiene la importación o continuación sin enviar el turno. No basta con ver `notLoaded` desde otro lector, ni con comprobar que existe un archivo de bloqueo. El cliente propietario debe liberar ese hilo. No borres el bloqueo ni fuerces la salida del proceso. Antes de una nueva cesión confirma la liberación, el mismo último cierre, la ausencia de otro escritor y la vigencia de la concesión. Si cambia el texto nativo o el ID, se conserva el rechazo genérico sin exponer detalles.

2. En el MCP HTTP autenticado de loopback, el operador habilita únicamente la importación con una entrada de `access.json`. El transporte stdio de Scheduler no ofrece importación. Usa la carpeta canónica y los ID nativos. Registra los nueve campos originales de la respuesta del propietario, incluidos los valores nulos. El siguiente ejemplo es ilustrativo. No reutilices su política para un hilo distinto. Las entradas antiguas que solo indicaban el último turno quedan denegadas.

```json
{
  "workspaces": ["C:\\Ensayos\\Orchard"],
  "codex_handoffs": {
    "hilo-nativo": {
      "workspace": "C:\\Ensayos\\Orchard",
      "turn_id": "ultimo-turno-nativo-cerrado",
      "settings": {
        "model": "modelo-original", "modelProvider": "openai",
        "sandbox": {"type": "readOnly", "networkAccess": false},
        "approvalPolicy": "on-request", "approvalsReviewer": "user",
        "reasoningEffort": "medium", "serviceTier": null,
        "disabledPluginIds": [], "activePermissionProfile": null
      }
    }
  }
}
```

3. Llama a `import_session` con `agent` igual a `codex`, `workspace` y `native_session_id`. No concedas `start` ni `continue` para este recorrido. Scheduler comprueba primero que el hilo sea persistente, que los turnos completos tengan ID únicos y fechas terminales válidas y que el último coincida con la cesión. Reanuda sin sobrescribir opciones. Exige estado `idle`, historial idéntico y configuración efectiva igual a la referencia. Si falla, detente. La configuración privada no se devuelve al cliente.
4. Para autorizar una continuación, el operador añade únicamente `continue_session_id` dentro del mismo objeto de cesión, con el `session_id` devuelto por Scheduler. Actualiza el archivo atómicamente. Envía `follow_up` con ese ID y una clave `request_id` única. Se vuelven a verificar el hilo, turno, carpeta, política y autorización. Tras avanzar el turno nativo, la concesión anterior no permite otro envío. Si hay duda del resultado, consulta primero el estado y conserva la clave para deduplicar.
5. Retira solo la entrada de ese hilo y conserva el registro. Comprueba que la importación y el reintento con la misma clave se rechazan. La revocación impide nuevos envíos, sin cancelar un turno ya aceptado. No reabras el hilo desde otro cliente sin verificar cierre y liberación.

La entrada local registra la decisión del operador. No es un bloqueo entre procesos ni detiene al propietario anterior. No se debe volver a abrir el hilo en otro cliente mientras Scheduler lo controle. Los registros nativos anteriores sin origen explícito requieren volver a importar con una cesión válida, aunque tengan un turno completado. Scheduler conserva su ID e historial si coinciden la configuración y el último turno conocido. Si cambió la cesión de un registro ya vinculado, se rechaza el cambio. Las importaciones ACP heredadas con acceso limitado no pueden retomar el hilo por una ruta alternativa. No edites el historial para suplir la evidencia.

### Preguntas de Claude

El [contrato de entrada de Anthropic](https://code.claude.com/docs/en/agent-sdk/user-input) permite pausar `query` en `canUseTool` cuando Claude invoca `AskUserQuestion`. El paquete restringe las herramientas a esa operación y rechaza las demás solicitudes. Una aprobación de Bash nunca aparece como formulario. El puente usa stdio privado. No necesita otro puerto.

Para responder se requiere permiso `answer`, la sesión, el turno y el ID de la pregunta activa. Cada clave es el texto exacto de la pregunta. Envía una etiqueta ofrecida o, para multiselección, una lista sin duplicados. Por ejemplo, `{"Color?":"Blue"}`. No se admiten respuestas libres. El SDK recibe las preguntas originales y las respuestas en `updatedInput`. El estado `submitted` indica envío. Solo se registra la respuesta tras recibir un resultado satisfactorio de la herramienta con el mismo ID.

Una continuación tras el cierre usa [resume con el UUID nativo](https://code.claude.com/docs/en/agent-sdk/sessions). Si el proceso muere durante una pregunta, se conserva el historial y el formulario pasa a `unavailable`. No se reconstruye el callback ni se repite el prompt. El permiso para contestar y la capacidad del adaptador son comprobaciones separadas.

En Windows, ejecuta desde un usuario de prueba aislado con el SDK junto al core y el CLI de ensayo firmado.

```powershell
& "$stage/node.exe" tests/claude_questions.mjs "$stage/session-scheduler.exe" "$trial/claude.exe" --login
```

Usa solo una cuenta de ensayo autorizada. El argumento opcional `--login` inicia el acceso interactivo en un directorio temporal nuevo antes de arrancar el core. Sin él, se prueba el perfil vacío. El ensayo crea un workspace separado, solicita una pregunta específica, responde Blue únicamente si coinciden el campo y las dos opciones, y exige evidencia del turno, UUID, autor y resultado. No imprime contenido de autenticación. El modo `--fixture` de packaging prueba el SDK y simula el CLI. Ninguno demuestra recepción en Dot.

## Recorrido y evidencia

1. Comprueba en Diagnóstico el proceso, acceso, suscripción y agentes. Desde Dot suscribe `question.asked`, `question.resolved` y `turn.completed`. Para restringir una suscripción usa `arguments.session_id`. Verifica que el cliente se conectó al perfil correcto descubriendo `answer_question` y `confirm_event`.
2. Llama a `delegate` con `agent`, `workspace`, `prompt` y una clave única `request_id`. Reutiliza esa clave al reintentar exactamente la misma operación. Para continuar usa `follow_up` con `session_id`, `prompt` y una clave nueva. Sin clave no hay deduplicación de dos solicitudes independientes.
3. Cuando Dot reciba la pregunta, consulta la sesión. Envía `answer_question` con `session_id`, `turn_id`, el ID del formulario como `request_id` y `answer` como objeto de claves y valores. Verifica el rechazo de otro ID y de una opción inválida. Para OpenCode, reinicia con el formulario pendiente antes de contestar. Para Claude, contesta con el callback vivo y ensaya la pérdida del proceso por separado. Comprueba que hay una sola respuesta y un solo turno.
4. Registra en Dot los ID observados en cada aviso automático. Tras recibirlo, llama a `confirm_event` con `session_id` y `event_id` del aviso. Doctor distingue el acuse explícito del HTTP del receptor. Se aceptan los últimos 32 eventos por suscripción activa y se conserva la confirmación mientras la suscripción exista. El acuse del cliente es una declaración de recepción. La evidencia de aceptación requiere observar el aviso automático en Dot.
5. Repite con los otros agentes y registra límites. Revoca el acceso de ensayo con entregas pendientes, comprueba el rechazo de lecturas y renovaciones y revisa el historial en Session Scheduler. Solo después de la aceptación atribuye y retira los recursos temporales.

## Prueba local sin credenciales personales

`node tests/windows_dot31.mjs <scheduler.exe>` crea un perfil temporal, simula la API V2, reinicia el core y verifica tres webhooks firmados y un acuse simulado. Añade la ruta de OpenCode como segundo argumento para usar el ejecutable real, o bien `codex <codex.exe>` o `claude <claude.exe>`. Se usan directorios temporales y un receptor loopback. Revisa el campo `status`. Un turno fallido también genera un aviso. Ninguna de estas variantes certifica recepción en Dot.

## Aceptación con el Secure Tunnel existente

El [cliente de Secure MCP Tunnel](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels) recoge solicitudes y las dirige al servidor configurado. En el entorno observado, v0.0.21 tiene un único destino MCP habitual, sin canal separado de ensayo. El cliente admite destinos por canal, pero añadir otro exige configuración y encaminamiento adicionales. Un segundo consumidor de la misma cola no garantiza qué versión atenderá cada llamada. No lo arranques.

Con el enlace intacto se puede verificar la continuidad del servicio habitual y realizar las pruebas del candidato por stdio. Los avisos del hilo de implementación solo acreditan el servicio habitual. El catálogo previo carece de `answer_question` y `confirm_event`. Para atribuir un aviso al candidato exige también una sesión creada en su perfil y los mismos ID de turno y evento en Session Scheduler y Dot. El HTTP del receptor por sí solo es insuficiente.

### Punto de control local

En PowerShell 7, guarda la salida de `tests/windows_secure_checkpoint.ps1` en un JSON privado nuevo y compara otra muestra con `-Baseline <ruta>`. Las referencias anteriores sin `observedLoopbackPort` no sirven. Verifica por separado que avanza el último sondeo y que cola y ocupación están a cero.

El puerto de diagnóstico [puede asignarse en cada arranque](https://github.com/openai/tunnel-client/blob/v0.0.21/docs/configuration.md#L1291-L1302). El script exige un único proceso `tunnel-client` en la ruta esperada y un único listener suyo en `127.0.0.1`. Comprueba el propietario del puerto y solo consulta allí `/readyz` y `/metrics`, sin proxy ni redirecciones. Antes y después exige una conexión TCP local establecida entre el cliente y el Scheduler original en `127.0.0.1:48321`, cotejando los dos extremos por proceso, dirección y puerto. Excluye las conexiones entrantes al diagnóstico y el tráfico no loopback. Otro destino loopback, propietarios ambiguos, cambios durante la muestra o ausencia de conexión impiden obtener el JSON. En reposo puede faltar esa conexión aunque el servicio funcione. No generes tráfico para forzarla.

En comparación ordinaria deben coincidir PID, inicio, ruta y puerto de ambos procesos y huellas de los ejecutables y del lanzador de Scheduler. Con `-Baseline <ruta> -AfterRestore` solo se permiten cambios de PID, inicio y puerto de diagnóstico del cliente si hay un inicio posterior. La salida acredita una observación TCP local en esos instantes. No confirma ruta HTTP, destino configurado de todas las solicitudes, identidad de cuenta, exclusividad del hilo, recepción en Dot ni capacidad de restaurar. El JSON no contiene secretos ni permite arrancar el cliente.

La versión 0.0.21 admite [perfiles de arranque](https://github.com/openai/tunnel-client/blob/v0.0.21/docs/configuration.md#L137-L169) y [referencias de entorno o archivo](https://github.com/openai/tunnel-client/blob/v0.0.21/docs/configuration.md#L253-L261). Para encabezados, [el lector de archivo interpreta texto](https://github.com/openai/tunnel-client/blob/v0.0.21/pkg/runtimeconfig/config.go#L1714-L1753). Esto no acredita que pueda resolver las referencias DPAPI de la instalación original. Falta verificar el mecanismo de lanzamiento que las conserva. No apuntes `file:` a un archivo DPAPI ni extraigas sus valores.

Para probar el contrato sin consultar procesos, archivos de configuración ni servicios reales, ejecuta `pwsh -NoProfile -File tests/windows_secure_checkpoint_test.ps1` en Windows. Los procesos, sockets, huellas, referencia y respuestas HTTP son simulados.

### Transición condicionada a autorización explícita

Antes de reservar tiempo, exige ensayos autenticados satisfactorios de los agentes que se van a probar, catálogo y suscripción compatibles, perfil de prueba con permisos mínimos y referencias de autenticación independientes. El operador debe poder iniciar exclusivamente el cliente original con su configuración intacta y comprobar el destino original. Sin ese mecanismo verificado, no empieces. No copies encabezados ni reutilices credenciales personales. No cambies rutas ni ejecutes dos consumidores simultáneos.

Si se autoriza un cambio temporal del destino del único cliente, reserva hasta 20 minutos para un recorrido preparado. Durante el cambio los avisos habituales pueden interrumpirse. No lo hagas mientras haya turnos o entregas habituales pendientes.

1. Minutos 0–2. Congela nuevas solicitudes, verifica el punto de control, la ausencia de turnos activos y el drenaje durante el plazo de 120 segundos. Aborta ante actividad o cambios.
2. Minutos 2–5. Mantén el Scheduler anterior en ejecución. El operador cambia solo el cliente al destino de ensayo ya preparado y su referencia de acceso. Verifica readiness, catálogo, perfil y suscripción antes de delegar. Si el catálogo está en caché o exige cambiar el conector, vuelve al estado original.
3. Minutos 5–15. Ejecuta el recorrido anterior. Registra la correlación de pregunta, respuesta, cierre y acuse. Ante cualquier discrepancia, o a más tardar en el minuto 15, comienza el retorno. No reenvíes operaciones ambiguas.
4. Minutos 15–20. Restablece el cliente original por su mecanismo de inicio y sus referencias intactas. Comprueba el destino original, ejecuta el script con `-Baseline <ruta> -AfterRestore` (solo admite cambios del cliente según el punto de control), verifica avance del sondeo, catálogo habitual y el siguiente cierre habitual en Dot. Si no se confirma, reporta la recuperación pendiente. No retires recursos.

El límite de tiempo acota el ensayo. La aceptación de otros agentes y la retirada de recursos de #37 quedan pendientes hasta tener evidencia y autorización suficientes.
