# Session Scheduler para escritorio

Abre Session Scheduler. La aplicación supervisa el servidor de su perfil. **Sesiones** muestra un resumen de las 20 sesiones más recientes: agente, workspace, identificadores, estado y desenlace. Marca **Mostrar archivadas** para incluir las archivadas. **Conexión** reúne el estado del servicio local, los agentes, el nivel máximo de Dot y la ruta remota. **Diagnóstico** muestra las etapas de conexión, la lectura MCP, la suscripción de finalización y la entrega de eventos. **Actualizar** vuelve a consultar el servicio.

En Windows y macOS, al cerrar la ventana, el servidor y la ruta siguen activos. Con **Solo local**, la app sigue sin publicar una ruta. Para volver a la ventana, inicia la app de nuevo o haz clic en el reloj de la bandeja de Windows o de la barra de menús de macOS. Haz clic con el botón derecho para consultar el estado, elegir **Abrir** o **Salir**. Si el sistema no permite crear el icono, cerrar la ventana también detiene la app.

**Salir** oculta la ventana y espera a que terminen los turnos en curso y se intente entregar sus avisos. Mientras espera, los mensajes de seguimiento quedan en cola. Al volver a abrir la app, se reanuda el procesamiento de la cola y se reintentan las entregas pendientes. Para interrumpir los turnos sin esperar, elige **Salir ya** en el menú del reloj.

La app instalada busca actualizaciones en segundo plano. **Salir** instala la versión lista después de esperar a los turnos y deja la app cerrada. **Reiniciar para actualizar** espera igual y vuelve a abrir la app. **Salir ya** cancela el reinicio y omite la instalación. Consulta la última comprobación, la versión disponible y los errores en **Conexión → Diagnóstico → Actualizaciones**.

La instalación interactiva de Windows y el primer arranque de la app instalada en macOS 13 o posterior activan el inicio en segundo plano al iniciar sesión. Para desactivarlo, ve a **Ajustes → Abrir al iniciar sesión → Desactivar**. En macOS, el sistema puede pedir autorización en **Ajustes del Sistema → General → Ítems de inicio**. El agente de inicio usa el ejecutable dentro de `~/Applications/Session Scheduler.app`. Si todavía tienes la versión de `/Applications`, sigue la [guía de migración](../packaging/windows-release.md#macos-apple-silicon).

En Windows, el perfil nuevo está en `%LOCALAPPDATA%\Session Scheduler\Connections`. La app no importa las sesiones anteriores. Para un ensayo, define `SCHEDULER_DESKTOP_PROFILE` con la ruta de una carpeta vacía fuera del workspace.

## Conectar Dot

1. Abre **Session Scheduler** desde Inicio. Comprueba el servidor en Conexión. Antes de publicar, la aplicación solo atiende en el equipo local.
2. En **Conexión → Workspaces → Agregar**, escribe un nombre y la ruta absoluta de la carpeta. Pulsa **Guardar**. Puedes repetirlo sin reconectar a Dot. Elige **Conectar Dot**.
3. Para usar el servicio de OpenCode que ya está en ejecución en Windows, activa la opción correspondiente. Después de guardar, elige **Salir** en la bandeja y vuelve a abrir Session Scheduler. La app comprueba la firma de la CLI y que el servicio escucha en loopback. Si tienes varios agentes, consulta la [guía de proveedores](../docs/proveedores.md).
4. Para Secure MCP Tunnel elige primero el nivel máximo. Revisa y confirma la publicación. Elige una de las rutas siguientes.

### Configurar por mí

Session Scheduler inicia OpenTunnel y guarda la identidad cifrada en el perfil. Windows guarda la clave. Si la ruta deja de funcionar, revisa el almacén de credenciales y la red antes de reintentar. No borres la identidad ni registres otro conector para recuperar el primero.

### Ya tengo un túnel

Para **HTTPS propio**, usa una URL estable como `https://mcp.ejemplo.com/mcp`. Publica el ingreso de la aplicación en un host dedicado. Reenvía también `/.well-known/` y `/oauth/` al mismo origen local. Conserva el encabezado `Authorization`. No expongas el puerto del core ni el lector de historial. Session Scheduler comprueba el certificado, el destino y el desafío OAuth. La prueba desde tu equipo no acredita que ChatGPT tenga acceso. Puedes usar Cloudflare con dominio estable, Tailscale Funnel, OpenTunnel externo u otro proxy HTTPS. Quick Tunnel y Tailscale Serve privado no sirven para el alta diaria.

Para **Secure MCP Tunnel**, comprueba en [Platform](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels) la asociación del túnel con el workspace de ChatGPT. Usa un cliente autorizado independiente de la instalación anterior. Indica el workspace y los puertos locales de ingreso y de disponibilidad. La app consulta `/readyz`, que no prueba la asociación ni la autenticación MCP. Copia la credencial MCP solo al configurar el cliente autorizado. Limpia el portapapeles. No introduzcas la clave de administración de Platform.

## Autorizar y comprobar la entrega

En ChatGPT registra la app como **Session Scheduler** en el workspace de ensayo. Elige la opción que corresponde a tu ruta:

- **Secure MCP Tunnel:** elige **Tunnel** en ChatGPT y selecciona el túnel que autorizaste para ese workspace. Usa la credencial MCP de Conexión para la autenticación bearer. No uses la clave de ejecución del cliente ni sigas los pasos de OAuth.
- **HTTPS propio y OpenTunnel:** usa la URL publicada con OAuth. Pulsa **Copiar código** en el navegador. La solicitud aparece arriba en Conexión. Si los códigos coinciden, elige el nivel máximo, pega el del navegador y pulsa **Aprobar**. Vuelve al navegador y pulsa **Continuar en ChatGPT**. Si los códigos no coinciden o no iniciaste la solicitud, recházala.

El máximo inicial es **Read-only**. Consulta los [niveles de acceso](../README.md#acceso-al-entorno). Pide a Dot que llame a `list_workspaces` y `list_sessions`. Una lectura válida puede devolver una lista vacía. Suscribe a Dot a `turn.completed`, `turn.recovery_required` y `queue.paused` antes de iniciar un turno inocuo. Espera el aviso sin consultar el estado y pide a Dot que confirme el evento con `confirm_event`. Consulta el acuse en **Diagnóstico → Entrega de eventos**. Se actualiza automáticamente. Compara los identificadores del evento, sesión y turno con los de la app. Repite tras reiniciar, sin crear otra conexión. La respuesta HTTP del callback por sí sola no prueba recepción.

Para retirar el acceso, revoca la conexión en la app. Comprueba que la credencial anterior no permite leer, actuar ni recibir avisos pendientes. La app conserva el historial y no elimina un proxy externo.

## Instalador y corte

Antes de compilar en modo release para Windows o macOS, configura `packaging/update-public-key.hex` según la [guía de publicación](../packaging/windows-release.md). Genera el instalador con `packaging/windows.ps1` y ejecuta `pwsh -NoProfile -File tests/windows_install.ps1 -Installer target/SessionSchedulerSetup.exe`. Para comprobar el aviso de autorización sin publicar, ejecuta `pwsh -NoProfile -File tests/windows_consent.ps1 -Install <carpeta-instalada>`. La prueba usa un perfil temporal y rechaza la solicitud local. El ensayo local no reemplaza la verificación con Dot. Conserva la instalación anterior hasta confirmar los dos turnos y la revocación. Antes de retirar recursos, atribuye cada proceso, arranque, archivo, credencial, suscripción, conector y túnel. No copies la base anterior ni retires datos o configuraciones de los agentes.

### Comprobar el CLI incluido sin iniciar sesión

El adaptador ACP 2.2.2 declara `@openai/codex ^0.160.1`. El paquete fija 0.179.0 mediante una excepción de npm limitada a esa dependencia. El [mínimo para GPT-6.3 Astra con inicio de sesión de ChatGPT](https://help.openai.com/en/articles/20001354-choosing-a-model-in-chatgpt) es 0.177.1. El adaptador usa el CLI incluido salvo que se indique otro ejecutable mediante `CODEX_PATH`. La versión de Codex Desktop se gestiona por separado.

El empaquetado de Windows ejecuta `tests/packaged_codex.mjs`. Para verificar una instalación, ejecuta `& "$bin\node.exe" tests/packaged_codex.mjs "$bin"` desde el repositorio con la ruta absoluta de instalación en `$bin`. La prueba usa un perfil vacío, comprueba el proveedor de un hilo efímero y exige que ACP solicite autenticación. No envía prompts ni verifica la disponibilidad de modelos o niveles de esfuerzo en una cuenta.
