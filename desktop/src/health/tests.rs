use super::*;
use crate::transport::Transport;

fn connection(mode: &'static str) -> Transport {
    let root = std::env::temp_dir().join(format!("scheduler-{}", getrandom::u64().unwrap()));
    let mut app = Transport::new(root, 0, 0, String::new());
    app.mode = mode;
    app
}

#[test]
fn fresh_open_has_no_problem() {
    let app = connection("secure");
    assert_eq!(app.health.stages().map(|(_, status)| status), [Status::Pending; 4]);
    assert_eq!(app.health.first_failure(), None);
    assert!(app.health.problems().is_empty());
}

use Problem::*;
use Classification::*;
use Status::*;

#[test]
fn secure_readyz_down() {
    let mut app = connection("secure");
    app.receive("disconnected");
    assert_eq!(app.health.problems(), [SecureDisconnected]);
    assert_eq!(SecureDisconnected.classification(), Transient);
    assert_eq!(app.health.first_failure(), Some(Stage::Tunnel));
    app.receive("connected");
    assert_eq!(app.health.stages().map(|(_, status)| status), [Pending, Healthy, Pending, Pending]);
    assert!(app.health.problems().is_empty());
}

#[test]
fn open_disconnected() {
    for event in ["reconnecting", "disconnected"] {
        let mut app = connection("open");
        app.receive(event);
        assert_eq!(app.health.problems(), [OpenDisconnected]);
        assert_eq!(OpenDisconnected.classification(), Transient);
        app.receive("connected");
        assert!(app.health.problems().is_empty());
    }
}

#[test]
fn own_https_failed() {
    for (event, problem, kind) in [
        ("tls_failed", HttpsFailed(RouteFailure::Tls), Permanent),
        ("auth_failed", HttpsFailed(RouteFailure::Auth), Permanent),
        ("wrong_ingress", HttpsFailed(RouteFailure::WrongIngress), Permanent),
        ("unreachable", HttpsUnreachable, Transient),
    ] {
        let mut app = connection("https");
        app.receive(event);
        assert_eq!(app.health.problems(), [problem]);
        assert_eq!(problem.classification(), kind);
        assert_eq!(app.health.first_failure(), Some(Stage::Route));
        app.receive("verified");
        assert_eq!(app.health.stages().map(|(_, status)| status), [Pending, Pending, Healthy, Pending]);
        assert!(app.health.problems().is_empty());
    }
}

#[test]
fn denied() {
    let mut app = connection("secure");
    app.receive("denied");
    assert_eq!(app.health.problems(), [Denied]);
    assert_eq!(Denied.classification(), Permanent);
    assert_eq!(app.health.first_failure(), Some(Stage::Dot));
    app.receive("accepted");
    assert!(app.health.problems().is_empty());
    assert_eq!(app.health.first_failure(), None);
}

#[test]
fn core_rejected() {
    let mut app = connection("open");
    app.receive("core_rejected");
    assert_eq!(app.health.problems(), [CoreRejected]);
    assert_eq!(CoreRejected.classification(), Permanent);
    app.receive("disconnected");
    assert_eq!(app.health.problems(), [OpenDisconnected, CoreRejected]);
    assert_eq!(app.health.first_failure(), Some(Stage::Dot));
    app.receive("connected");
    assert_eq!(app.health.first_failure(), Some(Stage::Dot));
    app.receive("accepted");
    assert!(app.health.problems().is_empty());
}

#[test]
fn dot_requires_read() {
    let mut app = connection("open");
    app.receive("authorized");
    assert_eq!(app.health.stages()[3].1, Pending);
    app.receive("accepted");
    app.receive("read_verified");
    app.receive("accepted");
    assert_eq!(app.health.stages()[3].1, Healthy);
    assert!(app.health.read_verified);
    app.receive("revoked");
    app.receive("read_verified");
    assert_eq!(app.health.stages()[3].1, Pending);
    assert!(!app.health.read_verified);
}

#[test]
fn subscription_failed() {
    let mut app = connection("open");
    assert_eq!(app.health.subscription, Subscription::Unchecked);
    app.receive("subscription_failed");
    app.receive("accepted");
    assert_eq!(app.health.problems(), [SubscriptionFailed]);
    assert_eq!(SubscriptionFailed.classification(), Permanent);
    app.receive("subscribed");
    assert!(app.health.problems().is_empty());
    assert_eq!(app.health.subscription, Subscription::Subscribed);
    app.receive("acknowledged");
    assert_eq!(app.health.subscription, Subscription::Subscribed);
    app.receive("unsubscribed");
    assert_eq!(app.health.subscription, Subscription::Removed);
}

#[test]
fn local_failure_precedes_tunnel() {
    let mut app = connection("secure");
    app.receive("disconnected");
    let now = std::time::Instant::now();
    app.health.snapshot(None, now);
    assert_eq!(app.health.first_failure(), Some(Stage::Local));
    let snapshot = serde_json::from_str(r#"{"sessions":[]}"#).unwrap();
    app.health.snapshot(Some(&snapshot), now);
    assert_eq!(app.health.stages().map(|(_, status)| status), [Healthy, Failed, Pending, Pending]);
    assert_eq!(app.health.first_failure(), Some(Stage::Tunnel));
}

#[test]
fn delivery_failed() {
    let mut health = Health::default();
    let now = std::time::Instant::now();
    let failed = serde_json::from_str(r#"{"sessions":[],"delivery":"failed"}"#).unwrap();
    health.snapshot(Some(&failed), now);
    assert_eq!(health.problems(), [DeliveryFailed]);
    assert_eq!(DeliveryFailed.classification(), Permanent);
    let accepted = serde_json::from_str(r#"{"sessions":[],"delivery":"callback_accepted"}"#).unwrap();
    health.snapshot(Some(&accepted), now);
    assert!(health.problems().is_empty());
}

#[test]
fn retrying_preserves_start() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut health = Health::default();
    let retry = serde_json::from_str(r#"{"sessions":[],"delivery":"retrying"}"#).unwrap();
    health.snapshot(Some(&retry), start);
    assert_eq!(health.problems(), [Retrying { since: start, observed: start }]);
    assert_eq!(health.problems()[0].classification(), Transient);
    let later = start + Duration::from_secs(61);
    health.snapshot(Some(&retry), later);
    assert_eq!(health.problems(), [Retrying { since: start, observed: later }]);
    let idle = serde_json::from_str(r#"{"sessions":[]}"#).unwrap();
    health.snapshot(Some(&idle), later);
    assert!(health.problems().is_empty());
    health.snapshot(Some(&retry), later);
    assert_eq!(health.problems(), [Retrying { since: later, observed: later }]);
}

#[test]
fn https_recovers_after_exit() {
    let mut app = connection("https");
    app.receive("read_verified");
    app.health.exited();
    app.receive("verified");
    assert!(app.health.problems().is_empty());
    assert_eq!(app.health.stages().map(|(_, status)| status), [Pending, Pending, Healthy, Pending]);
}

#[test]
fn revocation_retires_subscription_failure() {
    let mut app = connection("open");
    app.receive("subscription_failed");
    app.receive("revoked");
    assert!(app.health.problems().is_empty());
    assert_eq!(app.health.subscription, Subscription::Removed);
}

#[test]
fn callback_and_confirmations_are_distinct() {
    let snapshot: crate::snapshot::Snapshot = serde_json::from_str(r#"{
        "sessions":[], "delivery":"callback_accepted", "confirmed_event":"dot",
        "receipt":{"session_id":"s", "turn_id":"t", "event_id":"local"}
    }"#).unwrap();
    assert_eq!(snapshot.delivery, Some(crate::snapshot::Delivery::CallbackAccepted));
    assert_eq!(snapshot.confirmed_event.as_deref(), Some("dot"));
    let receipt = snapshot.receipt.unwrap();
    assert_eq!((receipt.session_id.as_str(), receipt.turn_id.as_str(), receipt.event_id.as_str()), ("s", "t", "local"));
}

#[test]
fn missing_open_identity_fails_the_tunnel_until_reconnected() {
    let mut app = connection("open");
    app.receive("identity_missing");
    assert!(app.route_failed);
    assert_eq!(app.health.first_failure(), Some(Stage::Tunnel));
    app.health.exited();
    assert_eq!(app.health.problems()[0].classification(), Permanent);
    app.receive("connected");
    assert!(!app.route_failed);
    assert!(app.health.problems().is_empty());
}

#[test]
fn periodic_https_success_preserves_consent_feedback() {
    let mut app = connection("https");
    app.receive("verified");
    app.receive("consent request");
    app.receive("expired request");
    app.receive("verified");
    assert_eq!(app.notice, Some("El código venció. Reinicia la autorización en ChatGPT."));
}

#[test]
fn tray_status_tracks_connection_stages_and_recovery() {
    let mut h = Health::default();
    assert_eq!(h.tray_status(false), "Iniciando");
    h.local = Status::Healthy;
    assert_eq!(h.tray_status(false), "Solo local");
    assert_eq!(h.tray_status(true), "Conectando");
    h.observe("https", "verified");
    assert_eq!(h.tray_status(true), "Ruta disponible");
    h.observe("https", "read_verified");
    assert_eq!(h.tray_status(true), "Dot conectado");
    h.observe("https", "unreachable");
    assert_eq!(h.tray_status(true), "Ruta caída");
    h.observe("https", "verified");
    assert_eq!(h.tray_status(true), "Dot conectado");
    h.observe("https", "denied");
    assert_eq!(h.tray_status(true), "Acceso denegado");
    h.exited();
    assert_eq!(h.tray_status(true), "Ruta caída");
    h.local = Status::Failed;
    assert_eq!(h.tray_status(true), "Servicio local no disponible");
}

#[test]
fn tray_recognizes_managed_routes_without_an_https_probe() {
    for mode in ["secure", "open"] {
        let mut h = Health::default();
        h.local = Status::Healthy;
        h.observe(mode, "connected");
        assert_eq!(h.tray_status(true), "Ruta disponible");
        h.observe(mode, "read_verified");
        assert_eq!(h.tray_status(true), "Dot conectado");
        h.observe(mode, "disconnected");
        let expected = if mode == "open" { "Reconectando" } else { "Ruta caída" };
        assert_eq!(h.tray_status(true), expected);
    }
}
