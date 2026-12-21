use crate::health::{Classification, Health, Problem, Stage};
use rune::{El, row, text};
use std::time::Duration;

fn cause(health: &Health) -> Option<&'static str> {
    let mut problems = health.problems();
    if !health.prolonged_outage {
        problems.retain(|p| p.stage() == Stage::Dot || p.classification() == Classification::Permanent);
    }
    health.stages().into_iter().find_map(|(stage, _)| stage_cause(&problems, stage))
}

pub(super) fn stage_cause(problems: &[Problem], stage: Stage) -> Option<&'static str> {
    // Stable ties keep Dot access ahead of subscription and delivery.
    let problem = problems.iter().copied().filter(|p| p.stage() == stage)
        .min_by_key(|p| p.classification() == Classification::Transient)?;
    Some(match problem {
        Problem::PortInUse => "El puerto del transporte está en uso.",
        Problem::CredentialsMissing => "Faltan credenciales o no se puede acceder al almacén de credenciales.",
        Problem::PackageMissing => "Falta el paquete de transporte. Reinstala la aplicación.",
        Problem::ConfigurationFailed => "No se pudo leer o validar la configuración de la ruta.",
        Problem::PermissionDenied => "Faltan permisos para ejecutar el transporte.",
        Problem::TransportExited => "El proceso de transporte terminó.",
        Problem::SecureDisconnected => "El túnel seguro se desconectó.",
        Problem::OpenDisconnected => "OpenTunnel se desconectó.",
        Problem::IdentityMissing => "Falta la identidad de OpenTunnel.",
        Problem::HttpsFailed(failure) => failure.message(),
        Problem::HttpsUnreachable => "Falló la comprobación HTTPS del túnel propio.",
        Problem::StartupDenied | Problem::Denied => "Se denegó el acceso a Dot.",
        Problem::CoreRejected => "Session Scheduler rechazó la solicitud de Dot.",
        Problem::SubscriptionFailed => "Falló la suscripción de Dot a los eventos de finalización.",
        Problem::DeliveryFailed => "Falló la entrega del aviso a Dot.",
        Problem::Retrying { since, observed } if observed.duration_since(since) <= Duration::from_secs(60) => return None,
        Problem::Retrying { .. } => "La entrega del aviso a Dot lleva más de un minuto en reintentos.",
    })
}

pub(crate) fn banner(health: &Health) -> Option<El> {
    let message = cause(health)?;
    let k = rune_theme_opencode::kit(true);
    Some(row().w_full().padding(12.0).gap(12.0).center_y().radius(6.0)
        .border(1.0, k.c.warning.fg)
        .child(text(message).font(k.ty.ui_medium).color(k.c.warning.fg).grow(1.0).wrap())
        .child(crate::button("banner-diagnostics", "Ver en Diagnóstico", false, |state| {
            state.show(crate::Pane::Diagnostics);
        })))
}

impl super::Setup {
    // The retry grace period can expire between transport events.
    pub(crate) fn tick_banner(&mut self, health: &Health) -> bool {
        let next = cause(health);
        std::mem::replace(&mut self.last_banner, next) != next
    }
}
