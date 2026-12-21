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
