# Acceso y revocación

En un perfil de ensayo, abre **Conexión** y registra dos workspaces. Autoriza a Dot y comprueba el nivel en Rune. Para OAuth se elige al aprobar la solicitud; para Secure MCP Tunnel, antes de publicar.

1. `dot_access.py`: con Read-only, `list_sessions` funciona y `delegate` falla. Con Auto-accept edits, comprueba nombres y rutas mediante `list_workspaces`. Delega en ambos con `runtimeMode: "supervised"` sin reconectar. Solicita `full-access` y exige `runtime_mode_exceeds_ceiling`.
2. Quita una carpeta. Consulta su historial con `inspect_session`, comprueba el rechazo de `follow_up` y vuelve a registrarla.
3. `revocation.py`: revoca con una entrega pendiente. La siguiente llamada debe fallar. Vuelve a autorizar y comprueba que el historial sigue disponible y los avisos retirados no se reenvían.

Repite con Dot solo en el perfil de ensayo autorizado. `events/list` enumera tipos de evento, no suscripciones.
