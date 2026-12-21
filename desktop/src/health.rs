#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage { Local, Tunnel, Route, Dot }

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Status { #[default] Pending, Healthy, Failed }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem { SecureDisconnected, OpenDisconnected, HttpsFailed, TransportExited, Denied, CoreRejected }

#[derive(Default)]
pub struct Health {
    local: Status,
    tunnel: Status,
    tunnel_problem: Option<Problem>,
    route: Status,
    dot: Status,
    access_problem: Option<Problem>,
}

impl Health {
    pub fn stages(&self) -> [Status; 4] {
        [self.local, self.tunnel, self.route, self.dot]
    }

    pub fn first_failure(&self) -> Option<Stage> {
        [Stage::Local, Stage::Tunnel, Stage::Route, Stage::Dot].into_iter()
            .zip(self.stages()).find(|(_, status)| *status == Status::Failed)
            .map(|(stage, _)| stage)
    }

    pub fn problems(&self) -> Vec<Problem> {
        self.tunnel_problem.into_iter()
            .chain((self.route == Status::Failed).then_some(Problem::HttpsFailed))
            .chain(self.access_problem)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification { Transient, Permanent }

impl Problem {
    pub fn classification(self) -> Classification {
        match self {
            Self::HttpsFailed | Self::Denied | Self::CoreRejected => Classification::Permanent,
            Self::SecureDisconnected | Self::OpenDisconnected | Self::TransportExited => Classification::Transient,
        }
    }
}

impl Health {
    pub fn exited(&mut self) {
        self.tunnel = Status::Failed;
        self.tunnel_problem = Some(Problem::TransportExited);
        self.route = Status::Pending;
    }

    pub fn observe(&mut self, mode: &str, event: &str) {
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
            "verified" => self.route = Status::Healthy,
            "tls_failed" | "auth_failed" | "wrong_ingress" | "unreachable" if mode == "https" => {
                self.route = Status::Failed;
            }
            "core_rejected" => {
                self.access_problem = Some(Problem::CoreRejected);
                self.dot = Status::Failed;
            }
            "denied" => {
                self.access_problem = Some(Problem::Denied);
                self.dot = Status::Failed;
            }
            "accepted" => {
                self.access_problem = None;
                self.dot = Status::Pending;
            }
            _ => {}
        }
    }
}
