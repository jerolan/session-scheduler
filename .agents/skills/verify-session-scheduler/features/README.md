# Recorridos de Session Scheduler

Ejecuta [la verificación local](../SKILL.md) desde la raíz. Cada ficha indica qué comprueba el core con dobles locales y qué queda por verificar con las aplicaciones reales.

| Recorrido | Evidencia local | Comprobación adicional |
| --- | --- | --- |
| [Acceso, workspaces y revocación](access.md) | `dot_access`, `revocation`, `acceptance` (stdio) | Consentimiento y vencimiento en Conexión |
| [Conexión, recuperación de la Ruta y Diagnóstico](connections.md) | `http_events`; aparte, `transport/`, `desktop/` y `desktop_delivery.py` | Filas y acciones en Windows con publicación de ensayo |
| [Segundo plano e inicio automático](connections.md#segundo-plano) | `tray`, `login`, `http_events`, `native_codex` | Bandeja en Windows, barra de menús en macOS, segunda apertura, Salir y Salir ya |
| [Turnos e historial](sessions.md) | `acceptance`, `http_events` | Sesiones en Rune, con y sin archivadas |
| [Cola de mensajes](queue.md) | `http_events`, `native_codex`, `forms`, `providers` | Conteo y motivo en Sesiones; aviso de pausa en Dot |
| [Importación de Codex](codex.md) | `native_codex` | Hilo persistente liberado por su propietario |
| [Aprobaciones](providers.md#aprobaciones) | `native_codex`, `forms`, `providers`, `acceptance` | Edición real y rechazo con motivo |
| [Preguntas nativas](questions.md) | `forms`, `windows_dot31` | OpenCode V2 y Claude autenticados por separado |
| [Avisos y acuse](events.md) | `windows_dot31`, `http_events` | Aviso automático en Dot y acuse en Diagnóstico |
| [Proveedores y ACP local](providers.md) | `providers`, `local_acp` en Rust | Agente real, continuidad, cambio de modelo y aviso a Dot |
