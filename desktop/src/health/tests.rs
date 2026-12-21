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
    assert_eq!(app.health.stages(), [Status::Pending; 4]);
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
    assert_eq!(app.health.stages(), [Pending, Healthy, Pending, Pending]);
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
    for event in ["tls_failed", "auth_failed", "wrong_ingress", "unreachable"] {
        let mut app = connection("https");
        app.receive(event);
        assert_eq!(app.health.problems(), [HttpsFailed]);
        assert_eq!(HttpsFailed.classification(), Permanent);
        assert_eq!(app.health.first_failure(), Some(Stage::Route));
        app.receive("verified");
        assert_eq!(app.health.stages(), [Pending, Pending, Healthy, Pending]);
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
    assert_eq!(app.health.first_failure(), Some(Stage::Tunnel));
    app.receive("connected");
    assert_eq!(app.health.first_failure(), Some(Stage::Dot));
    app.receive("accepted");
    assert!(app.health.problems().is_empty());
}

#[test]
fn dot_requires_read() {
    let mut app = connection("open");
    app.receive("authorized");
    assert_eq!(app.health.stages()[3], Pending);
    app.receive("accepted");
    app.receive("read_verified");
    app.receive("accepted");
    assert_eq!(app.health.stages()[3], Healthy);
    assert!(app.health.read_verified);
    app.receive("revoked");
    app.receive("read_verified");
    assert_eq!(app.health.stages()[3], Pending);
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
