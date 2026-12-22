# Turnos e historial

## Sub-features

Delegar, continuar, recuperar, cancelar y archivar. Consultar la misma sesión desde MCP y Rune.

## How to get to it (user POV)

En el cliente MCP autorizado, llama a `delegate` con `workspace`, `agent`, `runtimeMode: supervised` y `prompt`. Abre Sesiones en Rune, pulsa Actualizar y busca el `session_id`. Tras el cierre, revisa estado y desenlace en la misma lista. Si archivas la sesión, marca Mostrar archivadas.

## Driving it with MCP y Rune

- `acceptance.py`: sigue el turno con `inspect_session`. Tras el cierre, `follow_up` con `session_id`, `runtimeMode: supervised` y otro `prompt` conserva el contexto y añade un turno. Compara estado y desenlace con Sesiones en Rune cuando haya un perfil Windows de ensayo. Coteja el `runtimeMode` devuelto con `inspect_session`: en ACP heredado, `dot_access.py` pide `auto` al continuar y comprueba que se aplica `supervised`, incluso al consultar tras reiniciar.
- Si el turno sigue activo, comprueba la [entrega del mensaje](queue.md). En ACP heredado, `archive_session` también falla mientras queden mensajes en cola.
- En el ACP heredado de Codex y OpenCode, `cancel_turn` exige sesión y turno. Durante `cancelling` la sesión sigue visible y `archive_session` falla. Espera el resultado confirmado, incluso si ganó la finalización normal. Archiva por sesión: desaparece de `list_sessions`, pero `inspect_session` conserva historial y motivo.
- `http_events.py`: en el mismo recorrido heredado, tras interrumpir el core, busca el turno original. Si falta confirmación, sigue la [reconciliación](../../../../README.md#reconciliar-una-sesión-por-confirmar). Comprueba que la recuperación no repite el encargo ni sustituye un resultado posterior.

- Durante **Salir**, `test_quit_rejects_recovery_after_zero_count` exige `app_exiting` al intentar `reconnect_session` con el contador a cero. Tras **Salir ya**, coteja sesión y turno originales antes de continuar. Si falta el desenlace, verifica la recuperación sin repetir el encargo. En `native_codex.py`, `test_quit_now_recovers_before_auto_follow_up` simula la interrupción del core: exige `hold` y después `B` una sola vez y el recibo original al reintentar.

## Gotchas

Con `agent: acp`, sigue el [recorrido local](providers.md). No admite cancelar, archivar, reconciliar ni reconectar. Al reiniciar se pierde la autoridad para continuar, aunque quede historial.

Rune muestra hasta 20 sesiones recientes. Consulta los mensajes con `inspect_session` en el perfil autorizado. En ACP heredado compara los mensajes antes de reiniciar: el registro restaura el historial y el resultado vacíos. Un turno incierto no equivale a un fallo confirmado. No deduzcas que se puede continuar a partir de una lista vacía.
