# Acceso y revocación

## Sub-features

Lectura por carpeta, permisos de operación y retirada de acceso sin perder el historial.

## How to get to it (user POV)

El operador elige un perfil privado de Rune y configura `access.json` junto a `connection.json` según [Acceso local](../../../../docs/dot-windows.md#acceso-local). Con acceso de lectura, Dot consulta `list_sessions` y `list_providers` por MCP. Las capacidades del proveedor no conceden permisos. Para un [hilo importado de Codex](codex.md), verifica la cesión exacta en lugar de conceder `continue` general. No puede aprobarse una carpeta desde el chat de escritorio.

## Driving it with MCP

- `dot_access.py`: con lectura, `delegate` falla. Con `start` solo funciona en la carpeta exacta. `follow_up` sin `continue` falla. Al cambiar de carpeta, la sesión deja de aparecer y `inspect_session` la rechaza.
- `revocation.py`: con una entrega pendiente, revocar bloquea lecturas, delegación y renovación. Al devolver acceso al mismo proyecto, comprueba que vuelve el historial y que no se reenvían los avisos retirados.
- En un perfil de ensayo autorizado, reproduce esas acciones desde Dot, revisa el historial local en Rune y comprueba que la renovación falla mientras el acceso está revocado. `events/list` enumera tipos de evento, no suscripciones. Cambia el archivo de forma atómica.

## Gotchas

`{"revoked":true}` no revoca OAuth. Comprueba por separado la baja en el cliente. Nunca modifiques el perfil habitual para provocar un rechazo.
