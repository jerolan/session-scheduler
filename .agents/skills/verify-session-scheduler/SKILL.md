---
name: verify-session-scheduler
description: Verifica Session Scheduler por MCP y en Rune para Windows y macOS. Úsala para probar bandeja, barra de menús, instancia única, inicio de sesión, Salir, Salir ya, Conexión y Diagnóstico, proveedores ACP, opciones, consentimiento, vencimiento, workspaces, modos de ejecución, aprobaciones MCP, turnos, cola de mensajes, steer, reinicio de turnos, importación de Codex, preguntas de OpenCode o Claude, recuperación, avisos de Dot y acuses.
---

# Verificar Session Scheduler

Elige el recorrido en el [mapa](features/README.md). La prueba local ejecuta el core real con agentes y receptor simulados en loopback. La aceptación de Windows exige observar el candidato en Rune, el proveedor correspondiente y Dot.

La verificación no autoriza instalar dependencias, corregir producto, contactar servicios externos, enviar mensajes, modificar accesos reales, publicar ni desplegar. Para cada efecto externo exige autorización explícita y un plan de retirada. Si falta una herramienta, identifica versión, destino, red y efectos antes de pedir permiso para instalarla.

## Launch

Desde el proxy Windows lee `AGENTS.md`. Comprueba `ssh codex-linux 'cd /home/dev/projects/session-scheduler && git status -sb'` y las instrucciones del checkout. Ejecuta lo siguiente en Bash en ese host. Usa la toolchain ya instalada. El directorio de ejecución del usuario debe permitir ejecutar binarios y tener espacio para compilar.

```bash
cd /home/dev/projects/session-scheduler
export CARGO_HOME=$HOME/projects/.session-scheduler-tools/cargo RUSTUP_HOME=$HOME/projects/.session-scheduler-tools/rustup
export PATH=$CARGO_HOME/bin:$HOME/.local/share/mise/installs/node/24.22.0/bin:/usr/bin:/bin
.agents/skills/verify-session-scheduler/scripts/local.sh
```

Si `/run/user` no tiene espacio, usa `XDG_RUNTIME_DIR="$HOME" .agents/skills/verify-session-scheduler/scripts/local.sh` en lugar de la última línea. El script crea una carpeta privada y no cambia la configuración de otras sesiones.

El script verifica **HEAD**, no cambios de producto sin commit. Exporta ese árbol a una carpeta temporal privada, compila con Cargo bloqueado y sin red y ejecuta cada prueba en un proceso independiente. Los fixtures crean estado vacío, carpetas y puertos efímeros. No necesitan una cuenta ni un daemon previo. No reutilices un perfil personal.

## Doctor

`doctor.log` debe mostrar `HttpEvents.test_authenticated_discovery` y `OK`. Comprueba `initialize`, catálogo de eventos, rechazo de credencial incorrecta y protocolo. El script guarda revisión y huella del ejecutable. Cada arranque HTTP del recorrido Node espera `ping` autenticado del core hijo. Tras cualquier fallo revisa el log, corrige el requisito y vuelve a empezar en limpio.

Para un perfil Windows autorizado, comprueba ruta y versión del ejecutable, ACL privada, PID dueño del puerto loopback y lectura autenticada en Conexión. En el cliente configurado verifica `initialize`, `tools/list`, `events/list` y `list_sessions`. Una lista vacía vale. Comprueba que el catálogo ofrece `follow_up`, `queue`, `answer_question`, `confirm_event`, `list_approvals` y `respond_approval`. Con Read-only puedes listar y leer mensajes en cola, consultar aprobaciones y confirmar eventos; responder preguntas o aprobaciones exige al menos Supervised. Si la interfaz queda atascada, restablece solo el ensayo y repite el diagnóstico.

## Drive

- Local: `scripts/local.sh` ejecuta los recorridos del core en serie. Ejecuta aparte la prueba de [Conexión](features/connections.md). El nombre `windows_dot31.mjs` no implica una prueba de Windows: sin argumentos de proveedor simula V2 y el receptor. No pases credenciales ni un CLI real a esa variante.
- Para continuar una sesión ocupada, sigue [Cola de mensajes](features/queue.md). Comprueba `queue.paused` en `events/list`.
- Windows y macOS: para [segundo plano, salida e inicio automático](features/connections.md#segundo-plano), usa una cuenta desechable sin otra instancia, incluso oculta. El perfil de ensayo no aísla la instancia única ni el registro de inicio del usuario.
- Windows: en un entorno de pruebas ya preparado, define `$desktopExe` como la ruta absoluta del candidato y `$trial` como directorio privado nuevo. Desde la raíz del árbol de pruebas, `pwsh -NoProfile -File tests/windows_rune_smoke.ps1 -DesktopExe $desktopExe -EvidenceDir $trial` abre Rune con perfil propio. Para comprobar el historial real usa el perfil del ensayo con un solo propietario. No arranques otro core contra ese estado. Recorre Sesiones, Sesiones con Mostrar archivadas y Conexión en serie. Para Diagnóstico usa `windows_view.ps1` por separado: [escena `diagnostics` y acción `banner-diagnostics`](features/connections.md#interfaz-de-windows).
- Para Codex Desktop verifica el registro, el helper de headers y la aprobación local. Para Dot verifica cuenta, app, permisos y [ruta de conexión](../../../README.md#registro-de-la-mcp-app-en-chatgpt-y-dot). Sigue el [procedimiento de Windows](../../../docs/dot-windows.md). No redirijas Secure Tunnel ni arranques otro consumidor de su cola. Si solo hay acceso de lectura, termina en Doctor para ese destino.

### Regresión complementaria

En un checkout de ensayo con espacio suficiente y sin configuración del servicio habitual, ejecuta `cargo test --locked --offline` para las pruebas Rust. Para verificar cambios locales sin commit, compila allí con `cargo build --locked --offline` y ejecuta desde esa raíz los comandos Python y Node de [local.sh](scripts/local.sh) con el mismo aislamiento. Registra el diff bajo prueba. No presentes el resultado de HEAD como prueba de esos cambios.

Para el [smoke test de eventos en Windows](../../../tests/windows_private_events_smoke.ps1), usa PowerShell 7 en un proceso limpio, `$schedulerExe` del candidato y `$fixtureExe` compilado de `tests/acp_fixture_windows.rs` para el mismo destino. Ejecuta `pwsh -NoProfile -File tests/windows_private_events_smoke.ps1 -SchedulerExe $schedulerExe -FixtureExe $fixtureExe`. Comprueba por separado la ACL y persistencia de la suscripción. Este receptor no es Dot.

## Evidence

Conserva la ruta `evidence` del JSON final en Linux. En `$HOME/verify-session-scheduler.*` quedan `revision`, `binary.sha256`, `doctor.log`, `local_acp.log` con las pruebas Rust del protocolo, un log por suite Python y `windows_dot31.log` con las entregas y el resultado. Comprueba salida cero, casos ejecutados y `status: completed` del turno. Los resultados de fixture no prueban recepción externa.

En Windows guarda fuera del perfil un registro privado de acciones, hora UTC, versión, estado antes y después, IDs correlacionados y efectos observados. Contrasta mensajes con historial nativo y acuse con Rune. Verifica qué modificó incluso un modo de ensayo. Comparte solo alias y categorías de error, nunca credenciales, headers, firmas, challenges, URLs privadas, volcados ni estado completo.

Reporta por recorrido qué se ejecutó, dónde y qué faltó. Identifica la ruta intentada y el requisito ausente. No atribuyas un problema de preparación al producto. Continúa las comprobaciones independientes.

## Cleanup

Los fixtures cierran sus hijos y el script retira su carpeta temporal incluso al fallar. Comprueba que los logs sobreviven y que no quedan procesos del ensayo. Ante una interrupción, identifica el PID por ejecutable, inicio y carpeta antes de cerrarlo. Nunca mates por nombre.

Tras guardar el acuse, retira por el flujo nativo solo las suscripciones creadas y autorizadas para la prueba. Verifica su ausencia, revocación de la conexión de ensayo y retirada de la ruta si corresponde. Conserva las de dueño incierto. No edites el almacén. Elige **Salir** en la instancia de ensayo, espera a que terminen el escritorio, el core y el transporte y retira su estado desechable, sin borrar evidencias ni historial nativo. Comprueba que el servicio habitual sigue intacto.
