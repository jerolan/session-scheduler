# Conexión y Diagnóstico en Rune

Abre **Conexión** y comprueba **Servicio local**. Para ver las filas de Dot necesitas una publicación configurada fuera de la fase de limpieza.

## Prueba local sin publicar

Desde `desktop/` ejecuta `cargo test --locked --offline`. Conserva la salida y comprueba que pasan los casos de `connections::tests`, `health::tests` y `transport::tests`. Usan estados simulados del transporte y las filas reales de Rune. La prueba de URL comprueba el texto que Rune solicita copiar. El portapapeles del sistema y la navegación requieren una prueba de interfaz.

- **Acceso remoto**: exige **Reintentar ruta** solo si falló la ruta publicada. Autorizar a Dot no resuelve el fallo. Al recuperarse la ruta desaparece el botón. **Reintentar limpieza** corresponde a otra operación.
- **URL MCP**: en OpenTunnel y HTTPS, comprueba **Copiar** con la misma URL antes y después de autorizar. Si cae la ruta, conserva la última URL hasta recibir otra. Mientras espera la primera URL no hay nada que copiar. Secure Tunnel muestra **Bearer MCP** con **Copiar**. No registres el secreto.
- **Dot**: exige un solo estado. **Solicitud pendiente** tiene prioridad. Sin solicitud, espera **Autorizado** o **No autorizado** según el acceso vigente. Solo **No autorizado** ofrece **Abrir ChatGPT**.
- Con acceso vigente, incluso durante otra solicitud, busca **Revocar acceso**. Sin acceso vigente, busca **Cancelar conexión**.
- Excepción: tras revocar el acceso de Secure MCP Tunnel, exige **No autorizado** y **Retirar conexión**, sin bearer ni **Abrir ChatGPT**. Observa esta variante directamente: `windows_view.ps1` presupone el bearer cuando detecta una publicación segura.

## Diagnóstico

1. Con una ruta HTTPS de ensayo caída, comprueba que **Conexión** muestra el motivo encima del área desplazable. Pulsa **Ver en Diagnóstico**. En **Revisión por etapas** comprueba el orden **Servicio local → Túnel → Ruta (HTTPS) → Dot**. Busca **Primer fallo** en Ruta y el mismo motivo. Una etapa **Sin comprobar** no cuenta como fallo.
2. Con el transporte activo y fuera de limpieza, pulsa **Comprobar ahora**. Comprueba que se envía `check` y espera el resultado: HTTPS comprueba la ruta y Secure Tunnel consulta `/readyz` para Túnel. En OpenTunnel exige el botón deshabilitado y «OpenTunnel informa de su estado automáticamente». Vuelve a Conexión tras recuperarse: el aviso desaparece o muestra el siguiente problema.
3. Busca **Lectura MCP**, **Suscripción de finalización** y **Entrega de eventos** solo en **Diagnóstico → Detalle**. Autorizar a Dot puede dejar la lectura pendiente. **Última suscripción aceptada** registra la aceptación de `turn.completed`; comprueba la vigencia en el cliente. Un fallo de suscripción o entrega puede generar un aviso aunque Dot figure operativo. Para verificar el [acuse](events.md), compara los identificadores.

### Fallo y recuperación en Linux

Desde la raíz ejecuta `cargo build --locked --offline --manifest-path desktop/Cargo.toml`. Define `desktopExe` con la ruta absoluta de `scheduler-desktop` de depuración y `evidence` con una carpeta privada nueva. Ejecuta `python3 tests/desktop_delivery.py "$desktopExe" "$evidence"`. El ensayo simula el core y el transporte. En `delivery.{0,1,2}.json` exige `banner-diagnostics` solo en la segunda captura, con «Falló la entrega del aviso a Dot». Conserva `recovered.png`. Para reintentos, verifica en las pruebas de `connections::tests` que el aviso exige otra lectura que siga en reintento más de 60 segundos después de la primera.

## Interfaz de Windows

Con el candidato de ensayo, perfil aislado en `SCHEDULER_DESKTOP_PROFILE` y servicio en ejecución, usa `tests/windows_view.ps1 -DesktopExe $desktopExe -Tree $tree -Scene connections` desde la raíz en PowerShell. Usa rutas absolutas y un archivo privado nuevo para `$tree`. Contrasta las etiquetas y acciones con el estado preparado. Omite `-Actions` para observar sin cancelar la publicación.

Usa un `$tree` distinto por ejecución. Con la ruta caída añade `-Actions banner-diagnostics` a `-Scene connections` y comprueba que el árbol final contiene **Revisión por etapas**. Para entrar directamente usa `-Scene diagnostics`. Con una comprobación manual habilitada y autorizada añade `-Actions 'check-route,refresh'` y contrasta la etapa con el resultado del transporte.
