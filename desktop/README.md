# Session Scheduler para escritorio

Abre Session Scheduler. La ventana supervisa el servidor de su perfil. **Sesiones** consulta las sesiones activas y sin archivar. **Historial** incluye las archivadas y el último estado y desenlace que conserva el registro. **Actualizar** vuelve a consultar el servicio. Cerrar la ventana propietaria detiene el servidor. Finaliza los turnos en curso antes de cerrar.

El perfil predeterminado está en `%LOCALAPPDATA%\Session Scheduler` o `~/Library/Application Support/Session Scheduler`. Para ensayos usa una carpeta nueva con `SCHEDULER_DESKTOP_PROFILE`. El servicio crea el subdirectorio privado `state`. La ventana usa exclusivamente `GET /sessions` en un puerto de loopback independiente de MCP. El paquete incluye Codex CLI. Inicia sesión en Codex en el mismo perfil antes de delegar. Se admiten adaptadores instalados mediante `SCHEDULER_DESKTOP_ACP_COMMAND` y `SCHEDULER_DESKTOP_OPENCODE_COMMAND`. La autorización de workspaces se realiza por MCP.

## Preparación de una conexión

El operador instala `connection.json` en el perfil y provisiona las entradas necesarias del almacén del sistema. Ejemplo de los dos bloques opcionales con datos de ejemplo.

```json
{
  "open": {
    "issuer": "https://auth.example.org",
    "clientId": "chatgpt-client",
    "subject": "approved-user",
    "introspectionClient": "scheduler-resource"
  },
  "secure": {"port": 49211, "readyPort": 49212}
}
```

Para obtener el nombre exacto de la cuenta en el almacén del sistema, ejecuta el comando de tu plataforma con la misma ruta absoluta del perfil que usa la ventana. Sustituye `open` por `secure` para Secure MCP Tunnel. El comando funciona sin red y solo imprime el nombre de la entrada.

```powershell
$bin = "$env:LOCALAPPDATA\Programs\Session Scheduler"
& "$bin\node.exe" "$bin\transport\main.js" --entry open "$env:LOCALAPPDATA\Session Scheduler"
```

```sh
bin="/Applications/Session Scheduler.app/Contents/MacOS"
"$bin/node" "$bin/transport/main.js" --entry open "$HOME/Library/Application Support/Session Scheduler"
```

Provisiona la cuenta indicada en el servicio `Session Scheduler` del llavero mediante el gestor de credenciales compatible con `@napi-rs/keyring`. Guarda el secreto de introspección para `open` o el bearer MCP para `secure`. Mantén los secretos fuera de `connection.json` y de la línea de comandos. Pulsa otra vez el botón de la ruta y luego **Actualizar**. El nombre de introspección depende del perfil, el emisor y su cliente de introspección. Si usabas la entrada antigua `-introspection`, provisiona la nueva y vuelve a autorizar la app. El transporte conserva la clave `-identity` en el llavero y la identidad cifrada en `tunnel.enc`. Conserva el perfil al reiniciar.

- **OpenTunnel** requiere un emisor HTTPS con discovery, código de autorización con PKCE S256 obligatorio, renovación y revocación. El endpoint de introspección del mismo origen debe aceptar Basic y devolver active, iss, sub, client_id, aud, exp, token_type Bearer, scope mcp, grant_id estable y code_challenge_method S256. Estos dos últimos campos son requisitos adicionales del proveedor. Comprueba su compatibilidad antes del alta. El recurso es la URL HTTPS completa de MCP. La entrega queda en espera si vence el acceso hasta que ChatGPT presente una credencial vigente de la misma autorización.
- **Secure MCP Tunnel** usa el cliente ya provisionado por el operador. Configura su destino como `http://127.0.0.1:49211/mcp` y su puerto de readiness como 49212 o ajusta ambos números en el perfil de ensayo. El bearer de acceso a MCP debe tener al menos 32 caracteres. El cliente mantiene su propia credencial de control. Elige una ruta en Diagnóstico y pulsa Actualizar para observar sus comprobaciones.

## URI de retorno de ChatGPT para OpenTunnel

Para una conexión nueva, comprueba el modo anunciado por el emisor en **Diagnóstico**. En el proveedor OAuth registra exactamente la URI de retorno que indica ChatGPT para esa conexión. Evita comodines. La [guía de autenticación de OpenAI](https://developers.openai.com/plugins/build/auth) distingue dos modos.

- **Estable**. Si el emisor permite solo `https://chatgpt.com/connector_platform_oauth_redirect`, debe publicar `authorization_response_iss_parameter_supported: true` y devolver `iss` en cada redirección de autorización, también al denegar el consentimiento. Verifica que su valor coincide exactamente con `issuer` en el descubrimiento y con el emisor anunciado por el recurso MCP. El campo `iss` en la introspección del token cumple otra función.
- **Específica**. Sin ese anuncio, ChatGPT puede usar una URI propia de la conexión. Copia la URI exacta de la administración del servidor MCP al proveedor. Si el proveedor solo permite la estable, configura la identificación del emisor antes de dar de alta la app.

Un `401` inicial sin credenciales abre el flujo OAuth. Diagnóstico distingue esa solicitud de un token rechazado. La indicación de URI se basa en los metadatos. El registro dinámico del cliente (DCR) y la respuesta de autorización ocurren entre ChatGPT y el emisor. Verifica en el proveedor que el registro se completa y que el `clientId` del perfil coincide con el cliente autorizado.

### Evidencia de aceptación de #23

En el ensayo aislado de Windows con Rune instalado se observaron tres solicitudes MCP con challenge 401 y tres lecturas correctas de cada documento de descubrimiento. El único `POST /register` terminó en `400 dcr.redirect`. El emisor de ensayo exigía una única URI estable sin anunciar identificación del emisor. La traza confirma el rechazo de la lista de URI y no conserva los valores enviados. El flujo terminó antes del consentimiento, sin suscripción ni entregas.

En loopback se comprobó que el emisor descartable corregido devolvía el mismo `iss` en la aprobación y en la denegación, con PKCE S256 y comparación exacta de la URI. En un ensayo posterior, ChatGPT completó el registro y OAuth, leyó por MCP y renovó siete veces. Dot recibió un aviso automático con los identificadores del turno sintético. Se retiró la suscripción, se revocó el acceso y se cerró la ruta. Se usaron el core y el transporte instalados desde un arnés de ensayo, con un adaptador ACP ficticio. El emisor de ensayo queda fuera del producto. El despliegue requiere un proveedor administrado compatible con el contrato de introspección anterior.

Queda por verificar con Rune como proceso de arranque que el mismo conector funciona después del reinicio, que Dot recibe los avisos de Codex real antes y después del vencimiento efectivo sin otro login y que la revocación impide lecturas y entregas en la ruta real. El número de renovaciones por sí solo no demuestra la secuencia temporal.

### Reinicio local en Windows

Compila el adaptador de ensayo con `rustc --edition=2021 tests/acp_fixture_windows.rs -o acp_fixture_windows.exe` para Windows x64. Colócalo junto a los tres archivos `windows_secure_route.mjs`, `windows_open_restart.mjs` y `windows_open_stub.mjs` de `tests` en una carpeta de ensayo. Desde la carpeta de los ejecutables instalados de ensayo, ajusta la ruta y ejecuta lo siguiente en PowerShell.

```powershell
$tests = '..\restart-test'
.\node.exe "$tests\windows_secure_route.mjs" --doctor --fixture "$tests\acp_fixture_windows.exe"
.\node.exe "$tests\windows_open_restart.mjs"
```

Ambas pruebas crean perfiles temporales y eliminan sus entradas del almacén de Windows al terminar. Las rutas impresas contienen capturas y árboles de Rune.

- Secure usa readiness simulado y MCP en loopback. Crea y archiva un turno ficticio por MCP. Tras cerrar y abrir Rune comprueba el acceso autenticado, los identificadores, el estado, el desenlace y la fila de Historial. El registro conserva metadatos. Los mensajes y el resultado textual solo viven en memoria.
- OpenTunnel usa una copia temporal de los binarios con un sustituto local del SDK y del descubrimiento OAuth. Solo selecciona la ruta la primera vez. En el segundo arranque comprueba el desafío 401 local, la misma URL ficticia en Diagnóstico y la conservación de la identidad cifrada. No abre un túnel público.

## Aceptación coordinada con Dot

1. Con aprobación para abrir la ruta, elige OpenTunnel. Actualiza Diagnóstico y usa la URL indicada para registrar la app privada con OAuth. Habilita la app para Dot. Comprueba que ChatGPT puede llamar a list_sessions y descubrir turn.completed y que las rutas de diagnóstico devuelven 404.
2. Pide a Dot la suscripción temporal a turn.completed. Comprueba el challenge firmado hacia connectors.api.openai.com y el identificador de suscripción. Un challenge reutilizado puede estar en caché. Diagnóstico muestra la última aceptación observada. Confirma la vigencia de la suscripción temporal en Dot.
3. Delega una respuesta breve a Codex desde Dot en un workspace de ensayo aprobado. Correlaciona sesión y turno con el aviso automático. El estado del callback en Diagnóstico se refiere al último envío del proceso y requiere confirmación independiente en Dot.
4. Reinicia y compara la URL y la app. Espera al vencimiento real del acceso y repite la delegación. Confirma la renovación sin login en el proveedor y el aviso en Dot. Revoca en ChatGPT y verifica el rechazo de MCP y la ausencia de nuevas entregas. Comprueba que el registro local sigue disponible. Pausa la suscripción de ensayo y comprueba el estado en Dot.

## Distribución y pruebas

**Antes de aceptar el reemplazo en Windows**, si vas a reutilizar Secure MCP Tunnel, instala un cliente compatible fuera de `%LOCALAPPDATA%\SessionSchedulerLocal`. Comprueba con el operador que podrá conectarse al túnel ya provisionado con su credencial de control independiente y el destino y readiness indicados arriba. El instalador elimina el cliente antiguo y los scripts de arranque. Cancela si falta esa preparación. Una vez retirado el cliente anterior, inicia el cliente externo con esa configuración, selecciona Secure MCP Tunnel y comprueba readiness y una lectura MCP autenticada. La aplicación no inicia el cliente externo.

En un checkout limpio con Rust, Node 22 o superior y npm, usa `packaging/windows.ps1` con NSIS o `packaging/macos.sh` con las herramientas de Xcode. Los artefactos son `target/SessionSchedulerSetup.exe` y `target/SessionScheduler.pkg`. En Windows, el primer arranque del instalador pide confirmación antes de retirar una instalación reconocida en `%LOCALAPPDATA%\SessionSchedulerLocal`. Cierra primero Scheduler y Secure Tunnel. Se retiran ambos ejecutables (tunnel-client v0.0.21), los scripts Start-SessionScheduler y Get-DesktopMcpHeaders, el registro SQLite, las suscripciones, los eventos pendientes y la lista de proyectos de confianza. No hay copia ni migración. Los archivos desconocidos y las bases locales de OpenCode se conservan. Si ya existe scheduler-desktop.exe en el destino se omite la sustitución.

El modo silencioso se reserva a pruebas en `%TEMP%\<ensayo>\app`. Solo busca la instalación anterior dentro de esa misma carpeta de ensayo.

Para probar usa `pwsh -NoProfile -File tests/windows_install.ps1 -Installer target/SessionSchedulerSetup.exe`. El script usa una carpeta temporal, dos perfiles de ensayo y una credencial aleatoria de Secure que retira al terminar. El cliente de readiness es simulado. Para comprobar una sesión de prueba real previamente delegada por MCP, coloca su estado de ensayo en `<evidencia>/profile/state` con el servidor detenido. Ejecuta `tests/windows_rune_smoke.ps1 -DesktopExe <exe> -EvidenceDir <evidencia> -ExpectedSession <id> -ExpectedOutcome end_turn`. Las capturas contienen metadatos del perfil.

## Preparar la aceptación aislada en Windows

Antes del alta, contrasta el emisor con el [perfil OAuth y su ensayo local](../tests/oidc-provider/README.md). El ensayo no provisiona el emisor de producción.

Para un turno real usa una cuenta de Windows de ensayo con el paquete instalado, sin credenciales previas ni variables de autenticación heredadas. En una consola nueva sin sobrescrituras de adaptador, prepara el entorno solo para ese proceso. El paquete incluye `codex-acp.cmd`. Usa el paquete actualizado con el binario nativo de Codex incluido. Reemplaza los paquetes de ensayo anteriores que omitían esa dependencia opcional. Deja CODEX_PATH sin definir y usa la carpeta de instalación como directorio actual.

```powershell
$ErrorActionPreference = 'Stop'
$codex = '.\adapter\node_modules\@openai\codex\bin\codex.js'
$trial = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$env:CODEX_HOME = Join-Path $trial 'codex'
$env:SCHEDULER_DESKTOP_PROFILE = Join-Path $trial 'profile'
$workspace = Join-Path $trial 'workspace'
New-Item -ItemType Directory -Path $env:CODEX_HOME,$env:SCHEDULER_DESKTOP_PROFILE,$workspace | Out-Null
.\node.exe $codex --version
if ($LASTEXITCODE -ne 0) { throw 'Falta Codex en el paquete' }
.\node.exe $codex login
.\node.exe $codex login status
if ($LASTEXITCODE -ne 0) { throw 'Falta autenticar Codex en el perfil de ensayo' }
```

Completa el login en la interfaz oficial. Prepara la conexión de ensayo en ese perfil. Desde la misma consola abre `.\scheduler-desktop.exe` con la carpeta de instalación indicada arriba. Antes del primer turno comprueba por MCP que `list_sessions` está vacío. Si aparecen sesiones, detén el ensayo y revisa el perfil.

En el paso 3 usa `delegate` con `agent=codex`, la ruta absoluta de `$workspace` en `workspace` y una solicitud de respuesta breve sin comandos ni cambios de archivos en `prompt`. Si devuelve `approval_required`, muestra la ruta canónica y comprueba que corresponde exactamente a la carpeta de ensayo. Solo tras un sí explícito en el chat llama a `approve_workspace` con ese `attempt_id`. La aprobación continúa el encargo original. Evita repetir `delegate`. Tras la prueba cierra Rune y ejecuta `.\node.exe $codex logout` en esa consola antes de retirar el perfil de ensayo y sus entradas del llavero.

### Secure MCP Tunnel opcional

Para probar el [cliente oficial](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels) usa otro perfil con solo el bloque `secure`, dos puertos libres y una entrada de llavero nueva. Hace falta un túnel independiente autorizado con su propia credencial de control. Deja intacto el cliente habitual.

Ejecuta `tunnel-client help quickstart` y configura el perfil nuevo `rune23` para el destino HTTP local indicado arriba. Mantén la administración y `/ui` solo en loopback. Valida con `tunnel-client doctor --profile rune23 --explain`.

Con el cliente detenido comprueba el fallo de readiness en Diagnóstico. Inicia el cliente aislado con `tunnel-client run --profile rune23`. Comprueba readiness y una lectura de `list_sessions` desde la conexión de ensayo, además del rechazo sin bearer en el destino local. Detén solo ese cliente y confirma que cae readiness. Retira la conexión y las credenciales de ensayo. La prueba local con readiness simulado no acredita la conexión remota.
