# Conexión y Diagnóstico en Rune

Abre **Conexión** y comprueba **Servicio local**. Para ver las filas de Dot necesitas una publicación configurada fuera de la fase de limpieza.

## Prueba local sin publicar

Desde `desktop/` ejecuta `cargo test --locked --offline`. Conserva la salida y comprueba que pasan los casos de `connections::tests`, `health::tests` y `transport::tests`. Usan estados simulados del transporte y las filas reales de Rune. La prueba de URL comprueba el texto que Rune solicita copiar. El portapapeles del sistema y la navegación requieren una prueba de interfaz.

Con el core ya compilado en `target/debug/` y las dependencias de `transport/` preparadas, ejecuta desde la raíz `(cd transport && SCHEDULER_TEST_BINARY="$PWD/../target/debug/session-scheduler" npm test)`. Comprueba que se ejecutan los casos de OpenTunnel, HTTPS y Secure Tunnel. Sin el binario se omiten pruebas de integración.

- **Acceso remoto**: comprueba que **Reintentar ruta** no aparece ni siquiera tras un fallo. **Reintentar limpieza** corresponde a la retirada de la publicación.
- **URL MCP**: en OpenTunnel y HTTPS, comprueba **Copiar** con la misma URL antes y después de autorizar. Si cae la ruta, conserva la última URL hasta recibir otra. Mientras espera la primera URL no hay nada que copiar. Secure Tunnel muestra **Bearer MCP** con **Copiar**. No registres el secreto.
- **Dot**: exige un solo estado. **Solicitud pendiente** tiene prioridad. Sin solicitud, espera **Autorizado** o **No autorizado** según el acceso vigente. Solo **No autorizado** ofrece **Abrir ChatGPT**.
- Con acceso vigente, incluso durante otra solicitud, busca **Revocar acceso**. Sin acceso vigente, busca **Cancelar conexión**.
- Excepción: tras revocar el acceso de Secure MCP Tunnel, exige **No autorizado** y **Retirar conexión**, sin bearer ni **Abrir ChatGPT**. Observa esta variante directamente: `windows_view.ps1` presupone el bearer cuando detecta una publicación segura.

## Recuperación de la Ruta

Usa los casos de `transport::tests` en Linux para controlar el reloj. En una publicación de ensayo autorizada, registra la hora de cada intento y el motivo visible. Aísla un fallo por vez.

1. **Salida transitoria**. Identifica el proceso hijo del transporte por PID, ejecutable y perfil de ensayo. Finaliza solo ese hijo y comprueba que aparece otro y se recupera la conexión sin pulsar nada. Ante fallos consecutivos, espera reintentos sin límite a los 1, 2, 4, 8, 16, 32 y luego cada 60 segundos. Al conectar o verificar, la espera vuelve a 1 segundo.
2. **Túnel propio y Secure Tunnel**. Tras un resultado sano, espera otra comprobación a los 10 segundos: HTTPS comprueba la Ruta y Secure Tunnel consulta `/readyz` del cliente local. Interrumpe la respuesta del ensayo sin cerrar el transporte. Comprueba detección automática, la misma espera creciente y recuperación al restablecer el servicio. HTTP 408, 429 y 5xx en HTTPS también se reintentan.
3. **OpenTunnel**. Durante una reconexión propia busca **Túnel · Reconectando** en Conexión y **Reconectando** en Diagnóstico. Para cualquier caída transitoria de la Ruta, exige ausencia de banner por esa causa hasta los 60 segundos inclusive. Superado el minuto continuo debe aparecer, aunque haya varios intentos. Al recuperarse desaparece y la siguiente caída empieza de cero. Los avisos de Dot son independientes.
4. **Fallo permanente**. Ocupa el puerto de ensayo antes del arranque. Exige de inmediato «El puerto del transporte está en uso.» y ningún relanzamiento automático. Comprueba también que el banner identifica la causa concreta: credenciales, paquete o permisos faltantes, acceso denegado al arrancar, identidad de OpenTunnel ausente o configuración ilegible o inválida. En HTTPS, un certificado TLS inválido, un desafío OAuth incorrecto o un proxy que apunta a otro ingreso detienen las comprobaciones automáticas y muestran el motivo de inmediato. Un rechazo de una solicitud de Dot en marcha también avisa, pero no impide reiniciar el transporte si después termina.
5. **Comprobar ahora**. En Diagnóstico, pulsa durante la espera y comprueba un intento inmediato y una espera de 1 segundo si vuelve a fallar de forma transitoria. Repite tras liberar el puerto. Con una publicación administrada y el proceso detenido, el botón vuelve a arrancarlo incluso en OpenTunnel. Con el proceso activo envía `check` en HTTPS y Secure Tunnel. En OpenTunnel activo queda deshabilitado con «OpenTunnel informa de su estado automáticamente». Durante la limpieza tampoco está disponible.

## Diagnóstico

1. Con el banner de fallo HTTPS visible en **Conexión**, pulsa **Ver en Diagnóstico**. En **Revisión por etapas** comprueba el orden **Servicio local → Túnel → Ruta (HTTPS) → Dot**. Busca **Primer fallo** en Ruta y el mismo motivo. Una etapa **Sin comprobar** no cuenta como fallo.
2. Busca **Lectura MCP**, **Suscripción de finalización** y **Entrega de eventos** solo en **Diagnóstico → Detalle**. En un entorno nuevo sin actividad, exige «Sin actividad desde que abriste la app» en las dos primeras filas. Una captura antigua sin fechas debe abrirse. Autorizar a Dot puede dejar la lectura pendiente.
3. En `http_events.py` comprueba `test_last_read_survives_restart` y `test_last_completion_subscription_and_read_survive_restart`. Tras un `list_sessions` autenticado y una suscripción aceptada a `turn.completed`, compara `last_read_at` y `last_subscription_at` de `/sessions` antes y después de reabrir el mismo entorno. Consultar `/sessions` no actualiza la lectura. Renovar la suscripción actualiza la fecha; cancelarla conserva la última aceptación.
4. En Rune exige **Última lectura: AAAA-MM-DD HH:MM UTC** y **Última suscripción: AAAA-MM-DD HH:MM UTC** tras reabrir. Son fechas del entorno. Comprueba la vigencia en el cliente y cualquier rechazo o fallo actual junto a las fechas. Para verificar el [acuse](events.md), compara los identificadores.

### Fallo y recuperación en Linux

Desde la raíz ejecuta `cargo build --locked --offline --manifest-path desktop/Cargo.toml`. Define `desktopExe` con la ruta absoluta de `scheduler-desktop` de depuración y `evidence` con una carpeta privada nueva. Ejecuta `python3 tests/desktop_delivery.py "$desktopExe" "$evidence"`. El ensayo simula el core y el transporte. En `delivery.{0,1,2}.json` exige `banner-diagnostics` solo en la segunda captura, con «Falló la entrega del aviso a Dot». Conserva `recovered.png`. Para reintentos, verifica en las pruebas de `connections::tests` que el aviso exige otra lectura que siga en reintento más de 60 segundos después de la primera.

## Interfaz de Windows

Con el candidato de ensayo, perfil aislado en `SCHEDULER_DESKTOP_PROFILE` y servicio en ejecución, usa `tests/windows_view.ps1 -DesktopExe $desktopExe -Tree $tree -Scene connections` desde la raíz en PowerShell. Usa rutas absolutas y un archivo privado nuevo para `$tree`. Contrasta las etiquetas y acciones con el estado preparado. Omite `-Actions` para observar sin cancelar la publicación.

Usa un `$tree` distinto por ejecución. Con un fallo permanente de arranque añade `-Actions banner-diagnostics` a `-Scene connections` y comprueba que el árbol final contiene **Revisión por etapas**. Para una caída transitoria observa la misma ventana durante más de un minuto: el script abre una nueva y espera solo 12 segundos por elemento. Para entrar directamente usa `-Scene diagnostics`. Coteja ambas fechas con el estado preparado: el script solo valida el formato de las que encuentra. Con una comprobación manual habilitada y autorizada añade `-Actions 'check-route,refresh'` y contrasta la etapa con el resultado del transporte.
