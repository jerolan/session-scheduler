use crate::snapshot::Delivery;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage { Local, Tunnel, Route, Dot }

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Status { #[default] Pending, Healthy, Failed }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    SecureDisconnected,
    OpenDisconnected,
    HttpsFailed,
    IdentityMissing,
    TransportExited,
    PortInUse,
    CredentialsMissing,
    PackageMissing,
    PermissionDenied,
    Denied,
    CoreRejected,
    SubscriptionFailed,
    DeliveryFailed,
    Retrying { since: std::time::Instant, observed: std::time::Instant },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Subscription { #[default] Unchecked, Subscribed, Removed, Failed }

#[derive(Default)]
pub struct Health {
    local: Status,
    delivery_problem: Option<Problem>,
    tunnel: Status,
    tunnel_problem: Option<Problem>,
    route: Status,
    pub subscription: Subscription,
    pub read_verified: bool,
    access_problem: Option<Problem>,
}

impl Health {
    pub fn stages(&self) -> [(Stage, Status); 4] {
        let dot = if self.access_problem.is_some() {
            Status::Failed
        } else if self.read_verified {
            Status::Healthy
        } else {
            Status::Pending
        };
        [(Stage::Local, self.local), (Stage::Tunnel, self.tunnel),
            (Stage::Route, self.route), (Stage::Dot, dot)]
    }

    pub fn first_failure(&self) -> Option<Stage> {
        self.stages().into_iter().find(|(_, status)| *status == Status::Failed)
            .map(|(stage, _)| stage)
    }

    pub fn problems(&self) -> Vec<Problem> {
        self.tunnel_problem.into_iter()
            .chain((self.route == Status::Failed).then_some(Problem::HttpsFailed))
            .chain(self.access_problem)
            .chain((self.subscription == Subscription::Failed).then_some(Problem::SubscriptionFailed))
            .chain(self.delivery_problem)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification { Transient, Permanent }

impl Problem {
    pub fn stage(self) -> Stage {
        match self {
            Self::PortInUse | Self::CredentialsMissing | Self::PackageMissing | Self::PermissionDenied
                | Self::TransportExited | Self::SecureDisconnected | Self::OpenDisconnected | Self::IdentityMissing => Stage::Tunnel,
            Self::HttpsFailed => Stage::Route,
            Self::Denied | Self::CoreRejected | Self::SubscriptionFailed | Self::DeliveryFailed | Self::Retrying { .. } => Stage::Dot,
        }
    }

    pub fn classification(self) -> Classification {
        match self {
            Self::PortInUse | Self::CredentialsMissing | Self::PackageMissing | Self::PermissionDenied
                | Self::IdentityMissing | Self::HttpsFailed | Self::Denied | Self::CoreRejected | Self::SubscriptionFailed | Self::DeliveryFailed => Classification::Permanent,
            Self::SecureDisconnected | Self::OpenDisconnected | Self::TransportExited | Self::Retrying { .. } => Classification::Transient,
        }
    }
}

impl Health {
    pub fn snapshot(&mut self, snapshot: Option<&crate::snapshot::Snapshot>, now: std::time::Instant) {
        self.local = if snapshot.is_some() { Status::Healthy } else { Status::Failed };
        if let Some(snapshot) = snapshot {
            self.delivery_problem = match snapshot.delivery {
                Some(Delivery::Retrying) => match self.delivery_problem {
                    Some(Problem::Retrying { since, .. }) => Some(Problem::Retrying { since, observed: now }),
                    _ => Some(Problem::Retrying { since: now, observed: now }),
                },
                Some(Delivery::Failed) => Some(Problem::DeliveryFailed),
                _ => None,
            };
        }
    }

    pub fn unpublish(&mut self) {
        *self = Self { local: self.local, ..Self::default() };
    }

    pub fn restarting(&mut self) {
        self.tunnel_problem = None;
        self.tunnel = Status::Pending;
        if self.access_problem == Some(Problem::Denied) { self.access_problem = None; }
    }

    pub fn exited(&mut self) -> Classification {
        self.route = Status::Pending;
        self.read_verified = false;
        if self.tunnel_problem.is_some_and(|p| p.classification() == Classification::Permanent) {
            return Classification::Permanent;
        }
        if self.access_problem == Some(Problem::Denied) {
            self.tunnel = Status::Pending;
            self.tunnel_problem = None;
            return Classification::Permanent;
        }
        self.tunnel = Status::Failed;
        self.tunnel_problem = Some(Problem::TransportExited);
        Classification::Transient
    }

    pub fn observe(&mut self, mode: &str, event: &str) -> Option<RouteFailure> {
        let startup = match event {
            "port_in_use" => Some(Problem::PortInUse),
            "credential_required" => Some(Problem::CredentialsMissing),
            "package_missing" => Some(Problem::PackageMissing),
            "permission_denied" => Some(Problem::PermissionDenied),
            _ => None,
        };
        if startup.is_some() {
            self.tunnel = Status::Failed;
            self.tunnel_problem = startup;
        }
        let failure = match event {
            "tls_failed" => Some(RouteFailure::Tls),
            "auth_failed" => Some(RouteFailure::Auth),
            "wrong_ingress" => Some(RouteFailure::WrongIngress),
            "unreachable" => Some(RouteFailure::Unreachable),
            "identity_missing" => Some(RouteFailure::IdentityMissing),
            _ => None,
        };
        if failure == Some(RouteFailure::IdentityMissing) {
            self.tunnel = Status::Failed;
            self.tunnel_problem = Some(Problem::IdentityMissing);
        } else if failure.is_some() || event == "verified" {
            if mode == "https" {
                self.tunnel = Status::Pending;
                self.tunnel_problem = None;
            }
            self.route = if failure.is_some() { Status::Failed } else { Status::Healthy };
        }
        match event {
            "connected" => {
                self.tunnel = Status::Healthy;
                self.tunnel_problem = None;
            }
            "disconnected" if mode == "secure" => {
                self.tunnel = Status::Failed;
                self.tunnel_problem = Some(Problem::SecureDisconnected);
            }
            "reconnecting" | "disconnected" if mode == "open" => {
                self.tunnel = Status::Failed;
                self.tunnel_problem = Some(Problem::OpenDisconnected);
            }
            "core_rejected" => {
                self.access_problem = Some(Problem::CoreRejected);
            }
            "denied" => {
                self.access_problem = Some(Problem::Denied);
            }
            "accepted" | "authorized" => self.access_problem = None,
            "read_verified" | "revoked" => {
                self.access_problem = None;
                self.read_verified = event == "read_verified";
                if event == "revoked" { self.subscription = Subscription::Removed; }
            }
            "subscribed" => self.subscription = Subscription::Subscribed,
            "unsubscribed" => self.subscription = Subscription::Removed,
            "subscription_failed" => self.subscription = Subscription::Failed,
            _ => {}
        }
        failure
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RouteFailure { Tls, Auth, WrongIngress, Unreachable, IdentityMissing }
