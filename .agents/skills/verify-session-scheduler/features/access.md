# Acceso y revocación

## Conexión en Rune

En un perfil de ensayo con servicio local, verifica **Lectura autenticada**. En **Workspaces → Agregar**, indica nombre y ruta absoluta de una carpeta existente y pulsa **Guardar**. Registra otra carpeta y coteja ambas con `list_workspaces` tras autorizar a Dot.

Comprueba **Read-only** y **No caduca** en un formulario nuevo: para OAuth al aprobar la solicitud; para Secure MCP Tunnel antes de publicar. El nivel máximo rige todo el entorno. Selecciona otro nivel y **30 días sin uso**. Comprueba que se mueven ambas marcas y, tras autorizar, que Conexión muestra el nivel y el vencimiento en UTC. Si vence Secure MCP Tunnel, exige **No autorizado** sin bearer visible. Para volver a autorizarlo hay que retirar y configurar de nuevo la conexión de ensayo.

Para comprobar las vistas sin publicar, ejecuta `cargo test --locked --offline --manifest-path desktop/Cargo.toml connections::`. `dot_access.py` prueba que el core rechaza una autorización vencida antes de la limpieza del transporte. Estos ensayos no comprueban la renovación del plazo por uso real.

## Comprobaciones locales

1. `dot_access.py`: con Read-only, `list_sessions` funciona y `delegate` falla. Con Auto-accept edits, comprueba nombres y rutas mediante `list_workspaces`. Delega en ambos con `runtimeMode: "supervised"` sin reconectar. Solicita `full-access` y exige `runtime_mode_exceeds_ceiling`.
2. Con ese nivel, usa **Quitar** en Rune. Comprueba que la carpeta sigue en disco, que `inspect_session` conserva el historial y que `follow_up` devuelve `workspace_not_registered`. Vuelve a registrarla en Rune. Por MCP, `register_workspace` y `remove_workspace` con `path` requieren Full access; con niveles inferiores exige `full_access_required`.
3. `revocation.py`: revoca con una entrega pendiente. La siguiente llamada debe fallar. Vuelve a autorizar y comprueba que el historial sigue disponible y los avisos retirados no se reenvían.

En stdio sin política administrada, `acceptance.py` comprueba Read-only por defecto incluso con una autorización de Dot. Para delegar, inicia el proceso de ensayo con `SESSION_SCHEDULER_RUNTIME_MODE_CEILING=supervised` y usa una carpeta registrada. Envía `runtimeMode` en cada `delegate` y `follow_up`: bajo un nivel que permite delegar, omitirlo devuelve `runtime_mode_required` y enviar `read-only` devuelve `invalid_runtime_mode`.

Repite con Dot solo en el perfil de ensayo autorizado. `events/list` enumera tipos de evento, no suscripciones.
