use crate::snapshot::Delivery;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage { Local, Tunnel, Route, Dot }

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Status { #[default] Pending, Healthy, Reconnecting, Failed }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    SecureDisconnected,
    OpenDisconnected,
    HttpsFailed(RouteFailure),
    HttpsUnreachable,
    IdentityMissing,
    TransportExited,
    PortInUse,
    CredentialsMissing,
    PackageMissing,
    ConfigurationFailed,
    PermissionDenied,
    StartupDenied,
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
    outage_since: Option<std::time::Instant>,
    pub prolonged_outage: bool,
    local: Status,
    delivery_problem: Option<Problem>,
    tunnel: Status,
    tunnel_problem: Option<Problem>,
    route: Status,
    route_problem: Option<Problem>,
    pub subscription: Subscription,
    pub read_verified: bool,
    access_problem: Option<Problem>,
}

impl Health {
    pub fn tick_route(&mut self, now: std::time::Instant) {
        if self.tunnel_problem.or(self.route_problem).is_some_and(|p| p.classification() == Classification::Transient) {
            let since = *self.outage_since.get_or_insert(now);
            self.prolonged_outage = now.duration_since(since) > std::time::Duration::from_secs(60);
        }
    }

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
            .chain(self.route_problem)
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
            Self::PortInUse | Self::CredentialsMissing | Self::PackageMissing | Self::ConfigurationFailed
                | Self::StartupDenied | Self::PermissionDenied
                | Self::TransportExited | Self::SecureDisconnected | Self::OpenDisconnected | Self::IdentityMissing => Stage::Tunnel,
            Self::HttpsFailed(_) | Self::HttpsUnreachable => Stage::Route,
            Self::Denied | Self::CoreRejected | Self::SubscriptionFailed | Self::DeliveryFailed | Self::Retrying { .. } => Stage::Dot,
        }
    }

    pub fn classification(self) -> Classification {
        match self {
            Self::PortInUse | Self::CredentialsMissing | Self::PackageMissing | Self::ConfigurationFailed
                | Self::StartupDenied | Self::PermissionDenied
                | Self::IdentityMissing | Self::HttpsFailed(_) | Self::Denied | Self::CoreRejected | Self::SubscriptionFailed | Self::DeliveryFailed => Classification::Permanent,
            Self::HttpsUnreachable | Self::SecureDisconnected | Self::OpenDisconnected | Self::TransportExited | Self::Retrying { .. } => Classification::Transient,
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
        // A new process has not yet proved that the route recovered.
        if self.tunnel_problem == Some(Problem::TransportExited) { return; }
        self.tunnel_problem = None;
        self.tunnel = Status::Pending;
        if self.access_problem == Some(Problem::Denied) { self.access_problem = None; }
    }

    pub fn exited(&mut self) -> Classification {
        self.route = Status::Pending;
        self.route_problem = None;
        self.read_verified = false;
        if self.tunnel_problem.is_some_and(|p| p.classification() == Classification::Permanent) {
            return Classification::Permanent;
        }
        self.tunnel = Status::Failed;
        self.tunnel_problem = Some(Problem::TransportExited);
        Classification::Transient
    }

    pub fn observe(&mut self, mode: &str, event: &str) -> Option<RouteFailure> {
        if matches!(event, "connected" | "verified") {
            self.outage_since = None;
            self.prolonged_outage = false;
        }
        let startup = match event {
            "port_in_use" => Some(Problem::PortInUse),
            "credential_required" => Some(Problem::CredentialsMissing),
            "package_missing" => Some(Problem::PackageMissing),
            "permission_denied" => Some(Problem::PermissionDenied),
            "startup_denied" => Some(Problem::StartupDenied),
            "configuration_failed" if !self.tunnel_problem.is_some_and(|p| p.classification() == Classification::Permanent) => Some(Problem::ConfigurationFailed),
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
            self.route_problem = failure.map(|failure| match failure {
                RouteFailure::Unreachable => Problem::HttpsUnreachable,
                _ => Problem::HttpsFailed(failure),
            });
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
                self.tunnel = Status::Reconnecting;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteFailure { Tls, Auth, WrongIngress, Unreachable, IdentityMissing }

impl RouteFailure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Tls => "Revisa el certificado TLS del proxy.",
            Self::Auth => "El proxy no devuelve el desafío OAuth de Session Scheduler.",
            Self::WrongIngress => "El proxy no apunta al ingreso de esta aplicación.",
            Self::IdentityMissing => "Falta la identidad de OpenTunnel. No se registró otro hostname.",
            Self::Unreachable => "Dot necesita una URL HTTPS pública y alcanzable.",
        }
    }
}

impl Health {
    pub fn tray_status(&self, published: bool) -> &'static str {
        match self.first_failure() {
            Some(Stage::Local) => "Servicio local no disponible",
            Some(Stage::Tunnel | Stage::Route) => "Ruta caída",
            Some(Stage::Dot) => "Acceso denegado",
            None if self.local == Status::Pending => "Iniciando",
            None if !published => "Solo local",
            None if self.tunnel == Status::Reconnecting => "Reconectando",
            None if self.read_verified => "Dot conectado",
            None if self.tunnel == Status::Healthy || self.route == Status::Healthy => "Ruta disponible",
            None => "Conectando",
        }
    }
}
