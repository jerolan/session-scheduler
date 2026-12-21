use super::{connection, labels};
use crate::health::Health;
use std::time::{Duration, Instant};

fn visible(health: &Health) -> Vec<String> {
    crate::connections::banner(health).as_ref().map(labels).unwrap_or_default()
}

fn expect_delayed(health: &mut Health, message: &str) {
    let start = Instant::now();
    for second in [0, 59, 60] {
        health.tick_route(start + Duration::from_secs(second));
        assert!(visible(health).is_empty());
    }
    health.tick_route(start + Duration::from_secs(61));
    assert_eq!(visible(health), [message, "Ver en Diagnóstico"]);
}

#[test]
fn transport_exited() {
    let mut health = Health::default();
    health.exited();
    expect_delayed(&mut health, "El proceso de transporte terminó.");
    health.restarting();
    assert_eq!(visible(&health), ["El proceso de transporte terminó.", "Ver en Diagnóstico"]);
    health.observe("open", "connected");
    assert!(visible(&health).is_empty());
}

#[test]
fn secure_disconnected() {
    let mut health = Health::default();
    health.observe("secure", "disconnected");
    expect_delayed(&mut health, "El túnel seguro se desconectó.");
}

#[test]
fn open_disconnected() {
    let mut health = Health::default();
    health.observe("open", "disconnected");
    expect_delayed(&mut health, "OpenTunnel se desconectó.");
}

#[test]
fn https_failed() {
    let mut health = Health::default();
    health.observe("https", "unreachable");
    expect_delayed(&mut health, "Falló la comprobación HTTPS del túnel propio.");
}

#[test]
fn permanent_https_errors_warn_immediately() {
    for (event, cause) in [
        ("tls_failed", "Revisa el certificado TLS del proxy."),
        ("wrong_ingress", "El proxy no apunta al ingreso de esta aplicación."),
        ("auth_failed", "El proxy no devuelve el desafío OAuth de Session Scheduler."),
    ] {
        let mut health = Health::default();
        health.observe("https", event);
        assert_eq!(visible(&health), [cause, "Ver en Diagnóstico"]);
    }
}

#[test]
fn denied() {
    let mut health = Health::default();
    health.observe("open", "denied");
    assert_eq!(visible(&health), ["Se denegó el acceso a Dot.", "Ver en Diagnóstico"]);
}

#[test]
fn core_rejected() {
    let mut health = Health::default();
    health.observe("open", "core_rejected");
    assert_eq!(visible(&health), ["Session Scheduler rechazó la solicitud de Dot.", "Ver en Diagnóstico"]);
}

#[test]
fn subscription_failed() {
    let mut health = Health::default();
    health.observe("open", "subscription_failed");
    assert_eq!(visible(&health), ["Falló la suscripción de Dot a los eventos de finalización.", "Ver en Diagnóstico"]);
}

#[test]
fn delivery_failed() {
    let mut health = Health::default();
    let now = Instant::now();
    let snapshot = serde_json::from_str(r#"{"sessions":[],"delivery":"failed"}"#).unwrap();
    health.snapshot(Some(&snapshot), now);
    assert_eq!(visible(&health), ["Falló la entrega del aviso a Dot.", "Ver en Diagnóstico"]);
}

#[test]
fn retrying() {
    let mut health = Health::default();
    let now = Instant::now();
    let snapshot = serde_json::from_str(r#"{"sessions":[],"delivery":"retrying"}"#).unwrap();
    health.snapshot(Some(&snapshot), now);
    health.snapshot(Some(&snapshot), now + Duration::from_secs(61));
    assert_eq!(visible(&health), ["La entrega del aviso a Dot lleva más de un minuto en reintentos.", "Ver en Diagnóstico"]);
}

#[test]
fn retry_grace_period() {
    let mut health = Health::default();
    let now = Instant::now();
    let snapshot = serde_json::from_str(r#"{"sessions":[],"delivery":"retrying"}"#).unwrap();
    health.snapshot(Some(&snapshot), now);
    for seconds in [0, 59, 60] {
        health.snapshot(Some(&snapshot), now + Duration::from_secs(seconds));
        assert!(visible(&health).is_empty());
    }
}

#[test]
fn fresh_open() {
    let health = Health::default();
    assert!(visible(&health).is_empty());
}

#[test]
fn recovery_reveals_next_problem_then_clears() {
    let mut health = Health::default();
    let now = Instant::now();
    let snapshot = serde_json::from_str(r#"{"sessions":[],"delivery":"retrying"}"#).unwrap();
    health.snapshot(Some(&snapshot), now);
    let later = now + Duration::from_secs(61);
    health.snapshot(Some(&snapshot), later);
    health.observe("open", "subscription_failed");
    health.observe("open", "denied");
    health.observe("open", "disconnected");
    let start = Instant::now();
    health.tick_route(start);
    health.tick_route(start + Duration::from_secs(61));
    assert_eq!(visible(&health), ["OpenTunnel se desconectó.", "Ver en Diagnóstico"]);
    health.observe("open", "connected");
    assert_eq!(visible(&health)[0], "Se denegó el acceso a Dot.");
    health.observe("open", "accepted");
    assert_eq!(visible(&health)[0], "Falló la suscripción de Dot a los eventos de finalización.");
    health.observe("open", "subscribed");
    assert!(visible(&health)[0].contains("más de un minuto"));
    let delivered = serde_json::from_str(r#"{"sessions":[],"delivery":"callback_accepted"}"#).unwrap();
    health.snapshot(Some(&delivered), later);
    assert!(visible(&health).is_empty());
}

#[test]
fn opens_diagnostics() {
    // Navigation refreshes the local service. Isolate its profile from the user's app.
    if std::env::var_os("BANNER_TEST_CHILD").is_none() {
        let profile = std::env::temp_dir().join(format!("scheduler-{}", getrandom::u64().unwrap()));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("banner::opens_diagnostics")
            .env("SCHEDULER_DESKTOP_PROFILE", &profile)
            .env("BANNER_TEST_CHILD", "1")
            .status().unwrap();
        std::fs::remove_dir_all(profile).unwrap();
        assert!(status.success());
        return;
    }
    let (mut state, mut transport) = connection();
    transport.health.observe("open", "identity_missing");
    let banner = crate::connections::banner(&transport.health).unwrap();
    let link = banner.children.iter().find(|el| labels(el) == ["Ver en Diagnóstico"]).unwrap();
    let press = link.handlers.on_press.as_ref().unwrap();
    press(rune_el::states::States::one(&mut state), &mut rune::Tx::default());
    assert!(state.pane == crate::Pane::Diagnostics);
}

#[test]
fn tick_redraws_once_when_retry_crosses_one_minute_without_events() {
    let (mut state, mut transport) = connection();
    let start = Instant::now();
    let snapshot = serde_json::from_str(r#"{"sessions":[],"delivery":"retrying"}"#).unwrap();
    transport.health.snapshot(Some(&snapshot), start);
    let minute = start + Duration::from_secs(60);
    transport.health.snapshot(Some(&snapshot), minute);
    assert!(!state.connections.tick_banner(&transport.health));
    transport.health.snapshot(Some(&snapshot), minute + Duration::from_millis(1));
    assert!(state.connections.tick_banner(&transport.health));
    transport.health.snapshot(Some(&snapshot), minute + Duration::from_secs(1));
    assert!(!state.connections.tick_banner(&transport.health));
}

#[test]
fn recovered_retry_never_warns_from_a_cached_snapshot() {
    let mut health = Health::default();
    let start = Instant::now();
    let retry = serde_json::from_str(r#"{"sessions":[],"delivery":"retrying"}"#).unwrap();
    let accepted = serde_json::from_str(r#"{"sessions":[],"delivery":"callback_accepted"}"#).unwrap();
    health.snapshot(Some(&retry), start);
    let later = start + Duration::from_secs(61);
    assert!(visible(&health).is_empty());
    health.snapshot(Some(&accepted), later);
    assert!(visible(&health).is_empty());
}
