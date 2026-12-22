use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize, PartialEq)]
pub struct Session {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub agent: String,
    pub workspace: String,
    pub status: String,
    pub archived: bool,
    #[serde(default)]
    queued_count: usize,
    queue_pause: Option<String>,
    pub stop_reason: Option<String>,
    pub created_at: Option<String>,
    question: Option<Question>,
    permission_pending: Option<bool>,
    unavailable_reason: Option<String>,
}

#[derive(Deserialize, PartialEq)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
    pub receipt: Option<Receipt>,
    pub delivery: Option<Delivery>,
    pub confirmed_event: Option<String>,
    pub last_read_at: Option<String>,
    pub last_subscription_at: Option<String>,
    access: Option<Access>,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    CallbackAccepted,
    Retrying,
    Failed,
    AuthorizationRequired,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize, PartialEq)]
pub struct Receipt {
    pub session_id: String,
    pub turn_id: String,
    pub event_id: String,
}

#[derive(Deserialize, PartialEq)]
struct Question {
    status: String,
}

#[derive(Deserialize, PartialEq)]
struct Access {
    #[serde(rename="runtimeModeCeiling")]
    ceiling: Option<String>,
    revoked: bool,
    #[serde(rename="expiresAt")]
    expires_at: Option<String>,
    harnesses: Vec<String>,
}

pub fn utc_minute(at: &str) -> Option<String> {
    Some(format!("{} UTC", at.get(..16)?.replacen('T', " ", 1)))
}

impl Session {
    pub fn queue_label(&self) -> Option<String> {
        if let Some(reason) = self.queue_pause.as_deref() {
            let detail = match reason {
                "app_exiting" => "App saliendo",
                "provider_failed" => "Falló el proveedor",
                "recovery_required" => "Recuperación requerida",
                "access_revoked" => "Acceso revocado o vencido",
                _ => "Revisa la sesión",
            };
            return Some(format!("{} en cola · pausada · {detail}", self.queued_count));
        }
        (self.queued_count > 0).then(|| format!("{} en cola", self.queued_count))
    }

    pub fn project(&self) -> &str {
        Path::new(&self.workspace)
            .file_name()
            .and_then(|p| p.to_str())
            .unwrap_or(&self.workspace)
    }

    /// Minute precision of the recorded creation time, in UTC.
    pub fn created(&self) -> Option<String> {
        self.created_at.as_deref().and_then(utc_minute)
    }

    /// One line for a session that needs attention.
    pub fn attention(&self) -> Option<&'static str> {
        if self.permission_pending == Some(true) {
            return Some("Aprobación pendiente");
        }
        if self.question.as_ref().is_some_and(|q| q.status == "pending") {
            return Some("Pregunta pendiente de respuesta");
        }
        self.unavailable_reason.as_deref().map(|reason| match reason {
            "codex_question_unavailable" | "claude_question_unavailable" => {
                "Pregunta nativa · respuesta no disponible"
            }
            "codex_settings_changed" => "Cambió la configuración de Codex · continuación bloqueada",
            _ => "El agente no completó el turno",
        })
    }
}

impl Snapshot {
    /// Newest first. Rows recorded before creation times existed go last.
    pub fn recent(&self, archived: bool, limit: usize) -> (Vec<&Session>, usize) {
        let mut rows: Vec<_> = self.sessions.iter().filter(|s| archived || !s.archived).collect();
        rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let total = rows.len();
        rows.truncate(limit);
        (rows, total)
    }

    pub fn dot_expiry(&self) -> Option<String> {
        let access = self.access.as_ref().filter(|a| !a.revoked)?;
        Some(match &access.expires_at {
            None => "No caduca".into(),
            Some(date) => format!("30 días sin uso · Vence el {date}"),
        })
    }

    pub fn dot_permissions(&self) -> String {
        match &self.access {
            None => "Sin información".into(),
            Some(access) if access.revoked => "Acceso revocado".into(),
            Some(access) => crate::transport::LEVELS.iter()
                .find(|(mode,_)| Some(*mode) == access.ceiling.as_deref())
                .map_or("Sin autorización", |(_,label)| *label).into(),
        }
    }

    pub fn agents(&self) -> Option<String> {
        self.access.as_ref().map(|access| {
            if access.harnesses.is_empty() {
                "Ninguno".into()
            } else {
                access.harnesses.join(", ")
            }
        })
    }

    pub fn delivery(&self) -> &'static str {
        match self.delivery {
            Some(Delivery::CallbackAccepted) => "Último callback aceptado",
            Some(Delivery::Retrying) => "Entrega pendiente de reintento",
            Some(Delivery::Failed) => "Falló la entrega · revisa el callback",
            Some(Delivery::AuthorizationRequired) => "Entrega en espera · valida la autorización",
            _ => "Entrega en Dot pendiente de comprobar",
        }
    }

    pub fn confirmed_event(&self) -> &str {
        self.confirmed_event.as_deref().unwrap_or("sin constancia")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, created: Option<&str>, archived: bool) -> String {
        let created = created.map_or("null".into(), |at| format!("\"{at}\""));
        format!(r#"{{"session_id":"{id}","agent":"acp","workspace":"/w/{id}","status":"idle","archived":{archived},"created_at":{created}}}"#)
    }

    #[test]
    fn session_row_shows_pause_reason() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[
            {"session_id":"a","agent":"codex","workspace":"w","archived":false,"status":"failed","queued_count":3,"queue_pause":"provider_failed"}
        ]}"#).unwrap();
        assert_eq!(view.sessions[0].queue_label().as_deref(), Some("3 en cola · pausada · Falló el proveedor"));
    }

    #[test]
    fn session_row_shows_waiting_count() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[
            {"session_id":"a","agent":"codex","workspace":"w","archived":false,"status":"running","queued_count":3},
            {"session_id":"b","agent":"codex","workspace":"w","archived":false,"status":"idle","queued_count":0}
        ]}"#).unwrap();
        assert_eq!(view.sessions[0].queue_label().as_deref(), Some("3 en cola"));
        assert_eq!(view.sessions[1].queue_label(), None);
    }

    #[test]
    fn lists_the_newest_sessions_first_and_hides_archived_unless_asked() {
        let rows = [
            row("old", Some("2026-12-01T10:00:00+00:00"), false),
            row("legacy", None, false),
            row("new", Some("2026-12-20T09:30:00+00:00"), false),
            row("gone", Some("2026-12-19T08:00:00+00:00"), true),
        ];
        let view: Snapshot =
            serde_json::from_str(&format!(r#"{{"sessions":[{}]}}"#, rows.join(","))).unwrap();
        let ids = |rows: Vec<&Session>| rows.iter().map(|s| s.session_id.clone()).collect::<Vec<_>>();
        let (active, total) = view.recent(false, 20);
        assert_eq!((ids(active), total), (vec!["new".into(), "old".into(), "legacy".into()], 3));
        let (all, total) = view.recent(true, 2);
        assert_eq!((ids(all), total), (vec!["new".into(), "gone".into()], 4));
        assert_eq!(view.sessions[2].created().as_deref(), Some("2026-12-20 09:30 UTC"));
        assert_eq!(view.sessions[2].project(), "new");
        assert!(view.sessions[1].created().is_none());
    }

    #[test]
    fn summarizes_what_needs_attention_without_the_conversation() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[
            {"session_id":"s1","agent":"opencode","workspace":"w","archived":true,"status":"waiting",
             "permission_pending":true,"messages":[{"author":"User","text":"Hola"}],
             "question":{"id":"q1","questions":[],"status":"pending","answered_by":null}},
            {"session_id":"s2","agent":"codex","workspace":"w","archived":false,"status":"waiting",
             "question":{"id":"q2","questions":[],"status":"pending","answered_by":null}},
            {"session_id":"s3","agent":"codex","workspace":"w","archived":false,"status":"idle",
             "unavailable_reason":"codex_settings_changed"},
            {"session_id":"s4","agent":"codex","workspace":"w","archived":false,"status":"idle"}
        ]}"#).unwrap();
        let lines: Vec<_> = view.sessions.iter().map(Session::attention).collect();
        assert_eq!(
            lines,
            [
                Some("Aprobación pendiente"),
                Some("Pregunta pendiente de respuesta"),
                Some("Cambió la configuración de Codex · continuación bloqueada"),
                None,
            ]
        );
    }

    #[test]
    fn reports_access_delivery_and_receipt_and_keeps_legacy_snapshots_readable() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[],"delivery":"callback_accepted","confirmed_event":"evt_1",
            "receipt":{"session_id":"session_1","turn_id":"turn_1","event_id":"evt_1"},
            "access":{"runtimeModeCeiling":"auto-accept-edits","revoked":false,"harnesses":["opencode","acp"]}}"#).unwrap();
        assert_eq!(view.dot_permissions(), "Auto-accept edits");
        assert_eq!(view.agents().as_deref(), Some("opencode, acp"));
        assert_eq!(view.delivery(), "Último callback aceptado");
        assert_eq!(view.confirmed_event(), "evt_1");
        let receipt = view.receipt.unwrap();
        assert_eq!((receipt.session_id.as_str(), receipt.turn_id.as_str(), receipt.event_id.as_str()),
            ("session_1", "turn_1", "evt_1"));

        let legacy: Snapshot = serde_json::from_str(r#"{"sessions":[{"session_id":"s","agent":"codex","workspace":"w","status":"idle","archived":false}]}"#).unwrap();
        assert!(legacy.receipt.is_none() && legacy.sessions[0].created_at.is_none());
        assert_eq!(legacy.dot_permissions(), "Sin información");
        assert_eq!(legacy.agents(), None);
        assert_eq!(legacy.confirmed_event(), "sin constancia");

        let revoked: Snapshot = serde_json::from_str(r#"{"sessions":[],"access":{"revoked":true,"harnesses":[]}}"#).unwrap();
        assert_eq!(revoked.dot_permissions(), "Acceso revocado");
        assert_eq!(revoked.agents().as_deref(), Some("Ninguno"));
    }
}
