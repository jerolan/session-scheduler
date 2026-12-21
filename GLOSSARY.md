# Session Scheduler

Session Scheduler registra el trabajo que Dot delega a agentes de programación y le informa cuando ese trabajo termina.

## Lenguaje

**Sesión delegada**  
Sesión de un agente de programación a la que Dot encarga trabajo a través de Session Scheduler.

**Turno delegado**

Trabajo que un agente realiza para responder a un encargo de Dot dentro de una sesión delegada.

**Evento de finalización**  
Aviso que Session Scheduler emite hacia Dot cuando termina un turno delegado, incluso si el turno falla o se cancela.

**Suscripción de finalización**

Suscripción de Dot a los eventos de finalización de las delegaciones de su cuenta conectada.

**Sesión archivada**

Sesión delegada que deja de aparecer en el listado activo y conserva su historial.

**Workspace**

Carpeta de código en la que se abren y se agrupan sus sesiones delegadas.
_Evitar_: proyecto

**Entorno**

Instalación de Session Scheduler en un equipo, con sus workspaces y su ruta. Dot se conecta a un entorno, no a un workspace concreto.

**Ruta**

Camino público por el que Dot llega al Session Scheduler local. Puede ser OpenTunnel, un túnel seguro o un túnel propio del usuario. El túnel es el proceso que sostiene la ruta, no la ruta misma.

**Reconexión de sesión**

Restablecimiento del acceso a una sesión delegada existente para inspeccionar su historial o enviarle otro encargo.

**Recuperación requerida**

Estado de un turno cuyo desenlace sigue indeterminado después de agotar los intentos automáticos de recuperación.

**Mensaje en cola**

Encargo de Dot para una sesión delegada ocupada que espera a que termine el turno delegado en curso y después empieza como turno nuevo de la misma sesión.
