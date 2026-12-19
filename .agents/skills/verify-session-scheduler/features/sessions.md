# Turnos e historial

## Sub-features

Delegar, continuar, recuperar, cancelar y archivar. Consultar la misma sesión desde MCP y Rune.

## How to get to it (user POV)

En el cliente MCP autorizado, llama a `delegate` con `workspace`, `agent` y `prompt`. Abre Sesiones en Rune, pulsa Actualizar y busca el `session_id`. Abre Historial después del cierre.

## Driving it with MCP y Rune

- `acceptance.py`: sigue el turno con `inspect_session`. Tras el cierre, `follow_up` con `session_id` y otro `prompt` conserva el contexto y añade un turno. Compara autores, orden y resultado con ambas vistas de Rune cuando haya un perfil Windows de ensayo.
- En ACP, `cancel_turn` exige sesión y turno. Durante `cancelling` la sesión sigue visible y `archive_session` falla. Espera el resultado confirmado, incluso si ganó la finalización normal. Archiva por sesión: desaparece de `list_sessions`, pero `inspect_session` conserva historial y motivo.
- `http_events.py`: tras interrumpir el core, busca el turno original. Si falta confirmación, sigue la [reconciliación](../../../../README.md#reconciliar-una-sesión-por-confirmar). Comprueba que la recuperación no repite el encargo ni sustituye un resultado posterior.

## Gotchas

El registro persistente de ACP no garantiza que todo el texto sobreviva al reinicio. Un turno incierto no equivale a un fallo confirmado. No deduzcas que se puede continuar a partir de una lista vacía.
