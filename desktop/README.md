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

### Comprobar OpenTunnel antes de abrir la ruta

Desde la carpeta de instalación, usa el mismo perfil absoluto que abrirá Rune. En el ensayo aislado de Windows ejecuta lo siguiente después de preparar la conexión.

```powershell
.\node.exe .\transport\main.js --check-open $env:SCHEDULER_DESKTOP_PROFILE
if ($LASTEXITCODE -ne 0) { throw 'Revisa la configuración de OpenTunnel' }
```

En macOS usa `"$bin/node" "$bin/transport/main.js" --check-open "$HOME/Library/Application Support/Session Scheduler"` para el perfil predeterminado.

El comando lee el bloque `open`, comprueba que el llavero devuelve un secreto y consulta por HTTPS el descubrimiento del emisor sin enviar credenciales. No crea una identidad ni abre un túnel. Si termina con código 0, imprime `callback_stable` o `callback_specific` según el modo anunciado. Queda por probar el consentimiento y la validez del secreto mediante introspección durante una conexión real.

Con código 1, `profile_invalid` indica que debes revisar la ruta, el JSON, los cuatro campos de `open` y la URL HTTPS del emisor. Para `credential_required`, comprueba el acceso al llavero y la cuenta indicada por `--entry open`. Para `discovery_failed`, revisa la conectividad, el certificado y los metadatos exigidos arriba.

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

Compila el adaptador de ensayo con `rustc --edition=2021 tests/acp_fixture_windows.rs -o acp_fixture_windows.exe` para Windows x64. Colócalo junto a los archivos `windows_view.ps1`, `windows_view.mjs`, `windows_secure_route.mjs`, `windows_open_restart.mjs` y `windows_open_stub.mjs` de `tests` en una carpeta de ensayo. Desde la carpeta de los ejecutables instalados de ensayo, ajusta la ruta y ejecuta lo siguiente en PowerShell.

```powershell
$tests = '..\restart-test'
.\node.exe "$tests\windows_secure_route.mjs" --doctor --fixture "$tests\acp_fixture_windows.exe"
.\node.exe "$tests\windows_open_restart.mjs"
```

Ambas pruebas crean perfiles temporales y eliminan sus entradas del almacén de Windows al terminar. Las pruebas usan PowerShell 7 y UI Automation para leer la ventana del proceso de ensayo. El paquete release ignora los argumentos de depuración de Rune. Los archivos JSON guardan los textos de la interfaz.

- Secure usa readiness simulado y MCP en loopback. Crea y archiva un turno ficticio por MCP. Tras cerrar y abrir Rune comprueba el acceso autenticado, los identificadores, el estado, el desenlace y la fila de Historial. El registro conserva metadatos. Los mensajes y el resultado textual solo viven en memoria.
- OpenTunnel usa una copia temporal de los binarios con un sustituto local del SDK y del descubrimiento OAuth. Solo selecciona la ruta la primera vez. En el segundo arranque comprueba el desafío 401 local, la misma URL ficticia en Diagnóstico y la conservación de la identidad cifrada. No abre un túnel público.

## Aceptación coordinada con Dot

El operador prepara el paquete y el perfil aislado de Windows descritos abajo. Antes de abrir una ruta autorizada necesita un dominio HTTPS estable, identidad y consentimiento reales, claves administradas y autorizaciones persistentes según el [contrato del proveedor](../tests/oidc-provider/README.md). No publiques el emisor local de pruebas. Registra horas UTC, estados y coincidencias de identificadores en evidencia privada. Omite tokens, cabeceras, parámetros de URL y contenido de sesiones.

1. El operador configura el cliente público prerregistrado y la introspección del bloque `open`. Abre Rune instalado, elige OpenTunnel y actualiza Diagnóstico. Fija la URL HTTPS completa con `/mcp` como recurso y audiencia en el proveedor. Comprueba 401 sin credenciales y 404 en las rutas de diagnóstico. Registra una app privada con esa URL, OAuth, el mismo cliente y alcance `mcp`. El titular completa el consentimiento oficial. Habilita la app para Dot y verifica `list_sessions` vacío.
2. Pide a Dot una sola suscripción temporal a `turn.completed` vigente durante todo el ensayo. El receptor `connectors.api.openai.com` valida la firma del desafío. Confirma su aceptación mediante el alta de la suscripción activa en Dot. Diagnóstico solo muestra el último estado observado. Si se reutilizó un desafío en caché, anota esa limitación. Sin suscripción vigente, [el core](../src/events.rs) publica el desenlace local sin persistir un evento pendiente.
3. Desde Dot delega a Codex el turno A según las instrucciones de Windows. Compara los ID de sesión y turno de MCP con los del aviso automático recibido en Dot. Un callback aceptado por sí solo no acredita recepción. Anota el vencimiento del acceso usado para A según la auditoría del proveedor.
4. Tras finalizar A, cierra Rune y vuelve a iniciarlo desde la misma consola y perfil. Comprueba la misma URL, app, suscripción e Historial sin reconfigurar. Tras el vencimiento anotado, pide a Dot `list_sessions` y comprueba A. Correlaciona la lectura con un canje `refresh_token` exitoso y una introspección activa de la misma autorización, sin otro login. La renovación puede ser anticipada. Delega el turno B con otro mandato inocuo y comprueba su ID distinto y su aviso en Dot como en A.
5. Desde ChatGPT revoca el acceso de la app de ensayo. Comprueba en la auditoría del proveedor que recibió la revocación y desactivó la autorización completa. Pide a Dot otra lectura sin reconectar. Correlaciona los intentos de lectura y renovación del cliente con los rechazos del servicio y del proveedor. Si ChatGPT deja de enviar solicitudes, registra los rechazos sin observar como pendientes. Una desconexión local por sí sola no acredita revocación. Si esta no se confirma, revoca en el proveedor solo para limpiar el ensayo y deja el criterio sin aprobar. Comprueba el cese de avisos incluso con pendientes. Si no había entregas pendientes, deja esa comprobación abierta. Verifica ambos registros en Historial. Retira la suscripción y la app temporales, cierra Rune, verifica que la ruta dejó de responder por MCP y retira solo las credenciales de ensayo.

## Distribución y pruebas

**Antes de aceptar el reemplazo en Windows**, si vas a reutilizar Secure MCP Tunnel, instala un cliente compatible fuera de `%LOCALAPPDATA%\SessionSchedulerLocal`. Comprueba con el operador que podrá conectarse al túnel ya provisionado con su credencial de control independiente y el destino y readiness indicados arriba. El instalador elimina el cliente antiguo y los scripts de arranque. Cancela si falta esa preparación. Una vez retirado el cliente anterior, inicia el cliente externo con esa configuración, selecciona Secure MCP Tunnel y comprueba readiness y una lectura MCP autenticada. La aplicación no inicia el cliente externo.

En un checkout limpio con Rust, Node 22 o superior y npm, usa `packaging/windows.ps1` con NSIS o `packaging/macos.sh` con las herramientas de Xcode. Los artefactos son `target/SessionSchedulerSetup.exe` y `target/SessionScheduler.pkg`. En Windows, el primer arranque del instalador pide confirmación antes de retirar una instalación reconocida en `%LOCALAPPDATA%\SessionSchedulerLocal`. Cierra primero Scheduler y Secure Tunnel. Se retiran ambos ejecutables (tunnel-client v0.0.21), los scripts Start-SessionScheduler y Get-DesktopMcpHeaders, el registro SQLite, las suscripciones, los eventos pendientes y la lista de proyectos de confianza. No hay copia ni migración. Los archivos desconocidos y las bases locales de OpenCode se conservan. Si ya existe scheduler-desktop.exe en el destino se omite la sustitución.

El modo silencioso se reserva a pruebas en `%TEMP%\<ensayo>\app`. Solo busca la instalación anterior dentro de esa misma carpeta de ensayo.

Para comprobar OAuth en la instalación nueva, usa un paquete con Node.js 24.5 o posterior y `--check-open`. Necesitas npm y OpenSSL en el PATH. Desde la raíz, instala una vez las dependencias del ensayo y ejecuta la prueba en PowerShell.

```powershell
npm ci --ignore-scripts --prefix tests/oidc-provider
pwsh -NoProfile -File tests/windows_install.ps1 -Installer target/SessionSchedulerSetup.exe -CheckOpenOAuth
```

El script no descarga dependencias. Ejecuta el [contrato OAuth local](../tests/oidc-provider/README.md) con el Node instalado y una credencial temporal de Windows. Comprueba el vencimiento, la renovación y la revocación tras reiniciar el emisor en loopback. Con o sin la opción, rechaza paquetes que incluyan el emisor, bases SQLite o la configuración del perfil.

Para probar usa `pwsh -NoProfile -File tests/windows_install.ps1 -Installer target/SessionSchedulerSetup.exe`. El script usa una carpeta temporal, dos perfiles de ensayo y una credencial aleatoria de Secure que retira al terminar. El cliente de readiness es simulado. Para comprobar una sesión de prueba real previamente delegada por MCP, coloca su estado de ensayo en `<evidencia>/profile/state` con el servidor detenido. Ejecuta `tests/windows_rune_smoke.ps1 -DesktopExe <exe> -EvidenceDir <evidencia> -ExpectedSession <id> -ExpectedOutcome end_turn`. Los textos guardados contienen metadatos del perfil.

Para comprobar el historial con un turno real, usa un perfil de Codex ya autenticado y una consola sin `CODEX_PATH` ni adaptadores alternativos. Desde la carpeta instalada de ensayo ejecuta `.\node.exe "$tests\windows_codex_accept.mjs" --real-codex` con ambos archivos `windows_view` junto al script. Consume un turno de Codex. El script inicia el core instalado en loopback con un workspace nuevo, verifica el desenlace, abre Historial en Rune y vuelve a consultar el identificador nativo al reiniciar. No abre túneles. Conserva la evidencia con identificadores solo en el perfil de ensayo.

### Comprobar el CLI incluido sin iniciar sesión

El adaptador ACP 2.2.2 declara `@openai/codex ^0.160.1`. El paquete fija 0.179.0 mediante una excepción de npm limitada a esa dependencia. El [mínimo para GPT-6.3 Astra con inicio de sesión de ChatGPT](https://help.openai.com/en/articles/20001354-choosing-a-model-in-chatgpt) es 0.177.1. El adaptador usa el CLI incluido salvo que se indique otro ejecutable mediante `CODEX_PATH`. La versión de Codex Desktop se gestiona por separado.

El empaquetado de Windows ejecuta `tests/packaged_codex.mjs`. Para verificar una instalación, ejecuta `& "$bin\node.exe" tests/packaged_codex.mjs "$bin"` desde el repositorio con la ruta absoluta de instalación en `$bin`. La prueba usa un perfil vacío, comprueba el proveedor de un hilo efímero y exige que ACP solicite autenticación. No envía prompts ni verifica la disponibilidad de modelos o niveles de esfuerzo en una cuenta.

## Preparar la aceptación aislada en Windows

Antes del alta, contrasta el emisor con el [perfil OAuth y su ensayo local](../tests/oidc-provider/README.md). El ensayo no provisiona el emisor de producción.

Para usar una sesión de Codex ya autorizada conserva su entorno de acceso y aísla el perfil de Scheduler y el workspace. No leas ni copies credenciales. En una consola nueva sin sobrescrituras de adaptador, prepara el entorno solo para ese proceso. El paquete incluye `codex-acp.cmd`. Usa el paquete actualizado con el binario nativo de Codex incluido. Reemplaza los paquetes de ensayo anteriores que omitían esa dependencia opcional. Deja CODEX_PATH sin definir y usa la carpeta de instalación como directorio actual.

```powershell
$ErrorActionPreference = 'Stop'
$codex = '.\adapter\node_modules\@openai\codex\bin\codex.js'
$trial = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$env:SCHEDULER_DESKTOP_PROFILE = Join-Path $trial 'profile'
$workspace = Join-Path $trial 'workspace'
New-Item -ItemType Directory -Path $env:SCHEDULER_DESKTOP_PROFILE,$workspace | Out-Null
.\node.exe $codex --version
if ($LASTEXITCODE -ne 0) { throw 'Falta Codex en el paquete' }
.\node.exe $codex login status
if ($LASTEXITCODE -ne 0) { throw 'Falta autenticar Codex en el perfil de ensayo' }
```

Solo si falta acceso, pide al titular iniciar sesión mediante `.\node.exe $codex login` en una cuenta de Windows de ensayo y repite la comprobación. Prepara la conexión de ensayo en ese perfil. Desde la misma consola abre `.\scheduler-desktop.exe` con la carpeta de instalación indicada arriba. Antes del primer turno comprueba por MCP que `list_sessions` está vacío. Si aparecen sesiones, detén el ensayo y revisa el perfil.

En el paso 3 usa `delegate` con `agent=codex`, la ruta absoluta de `$workspace` en `workspace` y una solicitud de respuesta breve sin comandos ni cambios de archivos en `prompt`. Si devuelve `approval_required`, muestra la ruta canónica y comprueba que corresponde exactamente a la carpeta de ensayo. Solo tras un sí explícito en el chat llama a `approve_workspace` con ese `attempt_id`. La aprobación continúa el encargo original. Evita repetir `delegate`. Al terminar conserva el acceso previo de Codex. Usa `.\node.exe $codex logout` únicamente para un login creado exclusivamente en la cuenta de ensayo.

### Secure MCP Tunnel opcional

Para probar el [cliente oficial](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels) usa otro perfil con solo el bloque `secure`, dos puertos libres y una entrada de llavero nueva. Hace falta un túnel independiente autorizado con su propia credencial de control. Deja intacto el cliente habitual.

Ejecuta `tunnel-client help quickstart` y configura el perfil nuevo `rune23` para el destino HTTP local indicado arriba. Mantén la administración y `/ui` solo en loopback. Valida con `tunnel-client doctor --profile rune23 --explain`.

Con el cliente detenido comprueba el fallo de readiness en Diagnóstico. Inicia el cliente aislado con `tunnel-client run --profile rune23`. Comprueba readiness y una lectura de `list_sessions` desde la conexión de ensayo, además del rechazo sin bearer en el destino local. Detén solo ese cliente y confirma que cae readiness. Retira la conexión y las credenciales de ensayo. La prueba local con readiness simulado no acredita la conexión remota.
