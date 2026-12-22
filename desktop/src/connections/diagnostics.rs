use super::{badge, line, setting, Transport};
use crate::{health::{Health, Problem, Stage, Status, Subscription}, label, list, muted, State};
use rune::{col, row, El};

pub fn diagnostics(state: &State, transport: Option<&Transport>) -> El {
    let mut offline = Health::default();
    let health = match transport {
        Some(transport) => &transport.health,
        None => {
            offline.snapshot(None, std::time::Instant::now());
            &offline
        }
    };
    let first = health.first_failure();
    let stages = health.stages().into_iter().map(|(stage, status)| {
        let (key, name) = match stage {
            Stage::Local => ("service", "Servicio local"),
            Stage::Tunnel => ("tunnel", "Túnel"),
            Stage::Route => ("route", "Ruta (HTTPS)"),
            Stage::Dot => ("dot", "Dot"),
        };
        let status = match status {
            Status::Failed if first == Some(stage) => badge("Primer fallo", false),
            Status::Failed => badge("Falló", false),
            Status::Healthy => badge("Operativo", true),
            Status::Reconnecting => muted("Reconectando"),
            Status::Pending if stage == Stage::Local => muted("Pendiente"),
            Status::Pending if stage == Stage::Dot && transport.is_some_and(|t| t.authorized) => {
                muted("Autorizado · lectura pendiente")
            }
            Status::Pending => muted("Sin comprobar"),
        };
        let lines = if first == Some(stage) {
            super::banner::stage_cause(&health.problems(), stage).into_iter().map(line).collect()
        } else {
            Vec::new()
        };
        setting(key, name, lines, Some(status))
    }).collect();
    let heading = row().w_full().center_y().gap(8.0)
        .child(label("Revisión por etapas").grow(1.0))
        .child(crate::button("check-route", "Comprobar ahora", false, |state| {
            if let Some(server) = &mut state.server { server.transport.check_route(); }
        }).disabled(!transport.is_some_and(Transport::can_check)));
    let mut view = col().w_full().gap(12.0).child(heading);
    if transport.is_some_and(|t| t.mode == "open") {
        view = view.child(line("OpenTunnel informa de su estado automáticamente."));
    }
    view
        .child(list("stages", stages))
        .child(list("updates", vec![state.update.row()]))
        .child(label("Detalle"))
        .child(list("detail", detail(state, health)))
}

fn detail(state: &State, health: &Health) -> Vec<El> {
    const IDLE: &str = "Sin actividad desde que abriste la app";
    let snapshot = state.rows.as_ref().ok();
    let last_read = snapshot.and_then(|s| s.last_read_at.as_deref()).and_then(crate::snapshot::utc_minute);
    let last_subscription = snapshot.and_then(|s| s.last_subscription_at.as_deref()).and_then(crate::snapshot::utc_minute);
    let rejection = health.problems().into_iter().find_map(|problem| match problem {
        Problem::CoreRejected => Some("Solicitud rechazada por el Scheduler"),
        Problem::Denied => Some("Acceso rechazado"),
        _ => None,
    });
    let mut reading: Vec<_> = rejection.into_iter().map(line).collect();
    if let Some(at) = last_read {
        reading.push(line(format!("Última lectura: {at}")));
    } else if reading.is_empty() {
        reading.push(line(if health.read_verified { "Comprobada" } else { IDLE }));
    }
    let mut subscription = match health.subscription {
        Subscription::Removed => vec![line("Cancelada")],
        Subscription::Failed => vec![line("Falló la suscripción")],
        Subscription::Unchecked | Subscription::Subscribed => Vec::new(),
    };
    if let Some(at) = last_subscription {
        subscription.push(line(format!("Última suscripción: {at}")));
    } else if subscription.is_empty() {
        subscription.push(line(if health.subscription == Subscription::Subscribed {
            "Última suscripción aceptada"
        } else { IDLE }));
    }
    let mut rows = vec![
        setting("dot-reading", "Lectura MCP", reading, None),
        setting("dot-subscription", "Suscripción de finalización", subscription, None),
    ];
    let mut lines = Vec::new();
    if let Some(snapshot) = snapshot {
        lines.push(line(snapshot.delivery()));
        lines.push(line(format!("Último aviso confirmado en Dot · {}", snapshot.confirmed_event())));
        match &snapshot.receipt {
            Some(receipt) => {
                lines.push(line("Último acuse en este equipo · puede pertenecer a otra autorización. Compara con el aviso recibido en Dot."));
                lines.push(line(format!("Sesión · {}", receipt.session_id)));
                lines.push(line(format!("Turno · {}", receipt.turn_id)));
                lines.push(line(format!("Evento · {}", receipt.event_id)));
            }
            None => lines.push(line("Pide a Dot que se suscriba a turn.completed y confirme el aviso tras un turno de prueba.")),
        }
    } else {
        lines.push(line("Sin información del servicio local"));
    }
    rows.push(setting("dot-delivery", "Entrega de eventos", lines, None));
    rows
}

use rune_update::{machine::View, store::{ApplyFailureKind, FailedApply}};

#[derive(PartialEq, Eq)]
pub struct UpdateStatus {
    pub view: View,
    pub checked: Option<std::time::SystemTime>,
    pub failure: Option<FailedApply>,
    pub refresh_error: Option<String>,
}

impl Default for UpdateStatus {
    fn default() -> Self {
        Self { view: View::Disabled, checked: None, failure: None, refresh_error: None }
    }
}

impl UpdateStatus {
    fn row(&self) -> El {
        let checked = self.checked.map_or_else(|| "Sin comprobar".into(), |time| {
            let utc: chrono::DateTime<chrono::Utc> = time.into();
            utc.format("%Y-%m-%d %H:%M UTC").to_string()
        });
        let mut lines = vec![
            line(format!("Versión instalada: v{}", env!("CARGO_PKG_VERSION"))),
            line(format!("Última comprobación: {checked}")),
        ];
        let status = match &self.view {
            View::Disabled => "Actualizaciones desactivadas".into(),
            View::Starting | View::Idle | View::Checking => "Buscando actualizaciones…".into(),
            View::UpToDate => "Al día".into(),
            View::Downloading(v) => format!("Descargando v{v}…"),
            View::Ready(v) => format!("Lista para instalar: v{v}"),
            View::DownloadRequired(v) => format!("Descarga manual necesaria: v{v}"),
            View::Installing(v) => format!("Instalando v{v}…"),
            View::Installed(v) => format!("Instalada: v{v}"),
            View::Error(reason) => failure_message(reason),
        };
        // Rune suppresses a crashed version on the next scheduled check.
        if self.failure.is_none() || !matches!(self.view, View::UpToDate) {
            lines.push(line(status));
        }
        if let Some(reason) = &self.refresh_error && matches!(self.view, View::Ready(_)) {
            lines.push(line(failure_message(reason)));
        }
        if let Some(failure) = &self.failure {
            let version = &failure.version;
            lines.push(line(match failure.kind {
                ApplyFailureKind::ReplacementCrashed => format!("La versión v{version} no arrancó. Se restauró la versión anterior."),
                ApplyFailureKind::VerificationFailed => format!("Falló la verificación de v{version}."),
                ApplyFailureKind::RollbackFailed => format!("No se pudo restaurar la versión anterior tras instalar v{version}."),
                ApplyFailureKind::MechanismBlocked => format!("No se pudo reemplazar la aplicación con v{version}."),
            }));
        }
        setting("update-status", "Actualizaciones", lines, None)
    }
}

fn failure_message(reason: &str) -> String {
    let reason = reason.to_ascii_lowercase();
    // Keep remote URLs and local paths out of the UI.
    if let Some((_, status)) = reason.split_once("http status ")
        && let Ok(code @ 100..=599) = status.trim().parse::<u16>() {
        return format!("Falló la descarga: el servidor respondió con HTTP {code}.");
    }
    let message = if reason.contains("checksum") {
        "Falló la verificación: el archivo no coincide con la descarga esperada."
    } else if reason.contains("signature") {
        "Falló la verificación: la firma no es válida."
    } else if reason.contains("sequence") || reason.contains("replay") {
        "Falló la verificación: la secuencia de versiones no es válida."
    } else if reason.contains("verification") {
        "Falló la verificación del paquete de actualización."
    } else if reason.contains("tls") || reason.contains("certificate") {
        "Falló la descarga: no se pudo verificar el certificado del servidor."
    } else if reason.contains("dns") || reason.contains("connection") || reason.contains("network") {
        "Falló la descarga: no se pudo conectar con el servidor."
    } else if reason.contains("timeout") || reason.contains("timed out") {
        "Falló la descarga: se agotó el tiempo de espera."
    } else {
        "Falló la descarga: no se pudo obtener la actualización."
    };
    message.into()
}
