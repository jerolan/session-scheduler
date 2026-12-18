# Session Scheduler para escritorio

Abre Session Scheduler. La ventana supervisa el servidor de su perfil. **Sesiones** consulta las sesiones activas y sin archivar. **Historial** incluye las archivadas y el último estado y desenlace que conserva el registro. **Actualizar** vuelve a consultar el servicio. Cerrar la ventana propietaria detiene el servidor. Finaliza los turnos en curso antes de cerrar.

El perfil predeterminado está en `%LOCALAPPDATA%\Session Scheduler` o `~/Library/Application Support/Session Scheduler`. Para ensayos usa una carpeta nueva con `SCHEDULER_DESKTOP_PROFILE`. El servicio crea el subdirectorio privado `state`. La ventana usa exclusivamente `GET /sessions` en un puerto de loopback independiente de MCP. El adaptador incluido necesita Codex CLI ya autenticado y visible para el proceso. Se admiten adaptadores instalados mediante `SCHEDULER_DESKTOP_ACP_COMMAND` y `SCHEDULER_DESKTOP_OPENCODE_COMMAND`. La autorización de workspaces se realiza por MCP.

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

El servicio de credenciales se llama `Session Scheduler`. El nombre de cada entrada es el SHA-256 hexadecimal de la ruta absoluta del perfil en UTF-8, seguido de `-introspection` para el secreto del cliente de introspección o `-secure` para el bearer del MCP privado. El transporte crea su propia clave `-identity` y guarda la identidad de OpenTunnel cifrada en `tunnel.enc`. Las credenciales de acceso por autorización se guardan en el almacén del sistema. Conserva el mismo perfil al reiniciar.

- **OpenTunnel** requiere un emisor HTTPS con discovery, código de autorización con PKCE S256 obligatorio, renovación y revocación. El endpoint de introspección del mismo origen debe aceptar Basic y devolver active, iss, sub, client_id, aud, exp, token_type Bearer, scope mcp, grant_id estable y code_challenge_method S256. Estos dos últimos campos son requisitos adicionales del proveedor. Comprueba su compatibilidad antes del alta. El recurso es la URL HTTPS completa de MCP. La entrega queda en espera si vence el acceso hasta que ChatGPT presente una credencial vigente de la misma autorización.
- **Secure MCP Tunnel** usa el cliente ya provisionado por el operador. Configura su destino como `http://127.0.0.1:49211/mcp` y su puerto de readiness como 49212 o ajusta ambos números en el perfil de ensayo. El bearer de acceso a MCP debe tener al menos 32 caracteres. El cliente mantiene su propia credencial de control. Elige una ruta en Diagnóstico y pulsa Actualizar para observar sus comprobaciones.

## Aceptación coordinada con Dot

1. Con aprobación para abrir la ruta, elige OpenTunnel. Actualiza Diagnóstico y usa la URL indicada para registrar la app privada con OAuth. Habilita la app para Dot. Comprueba que ChatGPT puede llamar a list_sessions y descubrir turn.completed y que las rutas de diagnóstico devuelven 404.
2. Pide a Dot la suscripción temporal a turn.completed. Comprueba el challenge firmado hacia connectors.api.openai.com y el identificador de suscripción. Un challenge reutilizado puede estar en caché.
3. Delega una respuesta breve a Codex desde Dot en un workspace de ensayo aprobado. Correlaciona sesión y turno con el aviso automático. El estado del callback en Diagnóstico se refiere al último envío del proceso y requiere confirmación independiente en Dot.
4. Reinicia y compara la URL y la app. Espera al vencimiento real del acceso y repite la delegación. Confirma la renovación sin login en el proveedor y el aviso en Dot. Revoca en ChatGPT y verifica el rechazo de MCP y la ausencia de nuevas entregas. Comprueba que el registro local sigue disponible. Pausa la suscripción de ensayo y comprueba el estado en Dot.

## Distribución y pruebas

En un checkout limpio con Rust, Node 22 o superior y npm, usa `packaging/windows.ps1` con NSIS o `packaging/macos.sh` con las herramientas de Xcode. Los artefactos son `target/SessionSchedulerSetup.exe` y `target/SessionScheduler.pkg`. En Windows, el primer arranque del instalador pide confirmación antes de retirar una instalación reconocida en `%LOCALAPPDATA%\SessionSchedulerLocal`. Cierra primero Scheduler y Secure Tunnel. Se retiran ambos ejecutables (tunnel-client v0.0.21), los scripts Start-SessionScheduler y Get-DesktopMcpHeaders, el registro SQLite, las suscripciones, los eventos pendientes y la lista de proyectos de confianza. No hay copia ni migración. Los archivos desconocidos y las bases locales de OpenCode se conservan. Si ya existe scheduler-desktop.exe en el destino se omite la sustitución.

El modo silencioso se reserva a pruebas en `%TEMP%\<ensayo>\app`. Solo busca la instalación anterior dentro de esa misma carpeta de ensayo.

Para probar usa `pwsh -NoProfile -File tests/windows_install.ps1 -Installer target/SessionSchedulerSetup.exe`. El script usa una carpeta temporal, dos perfiles de ensayo y una credencial aleatoria de Secure que retira al terminar. El cliente de readiness es simulado. Para comprobar una sesión de prueba real previamente delegada por MCP, coloca su estado de ensayo en `<evidencia>/profile/state` con el servidor detenido. Ejecuta `tests/windows_rune_smoke.ps1 -DesktopExe <exe> -EvidenceDir <evidencia> -ExpectedSession <id> -ExpectedOutcome end_turn`. Las capturas contienen metadatos del perfil.
