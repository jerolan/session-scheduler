# Conexión en Rune

Abre **Conexión** y comprueba **Servicio local**. Para ver las filas de Dot necesitas una publicación configurada fuera de la fase de limpieza.

## Prueba local sin publicar

Desde `desktop/` ejecuta `cargo test --locked --offline`. Conserva la salida y comprueba que pasan los casos de `connections::tests` y `transport::tests`. Usan estados simulados del transporte y las filas reales de Rune. La prueba de URL comprueba el texto que Rune solicita copiar. El portapapeles del sistema y la navegación requieren una prueba de interfaz.

- **Acceso remoto**: exige **Reintentar ruta** solo si falló la ruta publicada. Autorizar a Dot no resuelve el fallo. Al recuperarse la ruta desaparece el botón. **Reintentar limpieza** corresponde a otra operación.
- **URL MCP**: en OpenTunnel y HTTPS, comprueba **Copiar** con la misma URL antes y después de autorizar. Si cae la ruta, conserva la última URL hasta recibir otra. Mientras espera la primera URL no hay nada que copiar. Secure Tunnel muestra **Bearer MCP** con **Copiar**. No registres el secreto.
- **Dot**: exige un solo estado. **Solicitud pendiente** tiene prioridad. Sin solicitud, espera **Autorizado** o **No autorizado** según el acceso vigente. Solo **No autorizado** ofrece **Abrir ChatGPT**.
- Con acceso vigente, incluso durante otra solicitud, busca **Revocar acceso** y **Entrega de eventos**. Sin acceso vigente, busca **Cancelar conexión**.

## Interfaz de Windows

Con el candidato de ensayo, perfil aislado en `SCHEDULER_DESKTOP_PROFILE` y servicio en ejecución, usa `tests/windows_view.ps1 -DesktopExe $desktopExe -Tree $tree -Scene connections` desde la raíz en PowerShell. Usa rutas absolutas y un archivo privado nuevo para `$tree`. Contrasta las etiquetas y acciones con el estado preparado. Omite `-Actions` para observar sin cancelar la publicación.
