use serde::Deserialize;

#[derive(Deserialize)]
pub struct Session {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub agent: String,
    pub workspace: String,
    pub status: String,
    pub archived: bool,
    pub stop_reason: Option<String>,
    #[serde(default)]
    messages: Vec<Message>,
    question: Option<Question>,
    permission_pending: Option<bool>,
    unavailable_reason: Option<String>,
    capabilities: Option<Capabilities>,
}

#[derive(Deserialize)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
    pub receipt: Option<Receipt>,
    delivery: Option<String>,
    confirmed_event: Option<String>,
    access: Option<Access>,
}

#[derive(Deserialize)]
pub struct Receipt {
    pub session_id: String,
    pub turn_id: String,
    pub event_id: String,
}

#[derive(Deserialize)]
struct Message {
    author: String,
    text: String,
}

#[derive(Deserialize)]
struct Question {
    id: String,
    questions: Vec<Prompt>,
    status: String,
    answered_by: Option<String>,
}

#[derive(Deserialize)]
struct Prompt {
    question: String,
    #[serde(default)]
    options: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    label: String,
}

fn author(name: &str) -> &str {
    match name {
        "Agent" => "Agente",
        "User" => "Tú",
        _ => name,
    }
}

impl Session {
    pub fn conversation(&self) -> Vec<String> {
        let mut lines: Vec<_> = self
            .messages
            .iter()
            .map(|message| format!("{} · {}", author(&message.author), message.text))
            .collect();
        if self.permission_pending == Some(true) {
            lines
                .push("Permiso pendiente · revisa el agente local. Dot no puede aprobarlo.".into());
        }
        if let Some(reason) = &self.unavailable_reason {
            lines.push(
                match reason.as_str() {
                    "codex_question_unavailable" | "claude_question_unavailable" => {
                        "Pregunta nativa · respuesta no disponible"
                    }
                    "codex_approval_unavailable" => {
                        "Permiso de herramienta · aprobación no disponible"
                    }
                    "codex_settings_changed" => {
                        "Cambió la configuración de Codex · continuación bloqueada"
                    }
                    _ => "El agente no completó el turno",
                }
                .into(),
            );
        }
        if let Some(question) = &self.question {
            lines.push(format!("Pregunta {} · {}", question.id, question.status));
            for prompt in &question.questions {
                lines.push(prompt.question.clone());
                if !prompt.options.is_empty() {
                    let labels: Vec<_> = prompt
                        .options
                        .iter()
                        .map(|option| option.label.as_str())
                        .collect();
                    lines.push(format!("Opciones · {}", labels.join(", ")));
                }
            }
            if let Some(by) = &question.answered_by {
                lines.push(format!("Respondió {}", author(by)));
            }
        }
        lines
    }

    pub fn capability_lines(&self) -> Vec<String> {
        let unknown = Capabilities::default();
        let capabilities = self.capabilities.as_ref().unwrap_or(&unknown);
        let operations = [
            (capabilities.start, "iniciar"),
            (capabilities.r#continue, "continuar"),
            (capabilities.answer, "responder"),
            (capabilities.cancel, "cancelar"),
            (capabilities.attach, "adjuntar"),
            (capabilities.reconnect, "reconectar"),
            (capabilities.archive, "archivar"),
            (capabilities.change_model, "cambiar modelo"),
        ];
        [
            (Some(true), "Capacidades de la sesión"),
            (Some(false), "No disponible"),
            (None, "Capacidad sin confirmar"),
        ]
        .into_iter()
        .filter_map(|(state, heading)| {
            let names: Vec<_> = operations
                .iter()
                .filter_map(|(support, name)| (*support == state).then_some(*name))
                .collect();
            (!names.is_empty()).then(|| format!("{heading} · {}", names.join(", ")))
        })
        .collect()
    }
}

#[derive(Deserialize)]
struct Access {
    start: bool,
    r#continue: bool,
    answer: bool,
    revoked: bool,
    harnesses: Vec<String>,
}

fn available(operations: &[(bool, &str)], empty: &str) -> String {
    let names: Vec<_> = operations
        .iter()
        .filter_map(|(enabled, name)| enabled.then_some(*name))
        .collect();
    if names.is_empty() {
        empty.to_owned()
    } else {
        names.join(", ")
    }
}

impl Snapshot {
    pub fn dot_permissions(&self) -> String {
        let permissions = match &self.access {
            None => "sin información".into(),
            Some(access) if access.revoked => "acceso revocado".into(),
            Some(access) => available(
                &[
                    (access.start, "iniciar"),
                    (access.r#continue, "continuar"),
                    (access.answer, "responder"),
                ],
                "solo lectura",
            ),
        };
        format!("Permisos de Dot · {permissions}")
    }

    pub fn doctor(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(access) = &self.access {
            let harnesses = if access.harnesses.is_empty() {
                "ninguno".into()
            } else {
                access.harnesses.join(", ")
            };
            lines.push(format!("Agentes disponibles · {harnesses}"));
        }
        lines.push(self.dot_permissions());
        lines.push("Última entrega del Scheduler local · puede pertenecer a otra ruta".into());
        lines.push(
            match self.delivery.as_deref() {
                Some("callback_accepted") => "Último callback aceptado",
                Some("retrying") => "Entrega pendiente de reintento",
                Some("failed") => "Falló la entrega · revisa el callback",
                Some("authorization_required") => "Entrega en espera · valida la autorización",
                _ => "Entrega en Dot pendiente de comprobar",
            }
            .into(),
        );
        lines.push(format!(
            "Último aviso confirmado en Dot · {}",
            self.confirmed_event.as_deref().unwrap_or("sin constancia")
        ));
        lines
    }
}

#[derive(Default, Deserialize)]
struct Capabilities {
    start: Option<bool>,
    r#continue: Option<bool>,
    answer: Option<bool>,
    cancel: Option<bool>,
    attach: Option<bool>,
    reconnect: Option<bool>,
    archive: Option<bool>,
    change_model: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_each_capability_from_the_row_independently_of_agent_and_dot_access() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[
            {"session_id":"s1","agent":"acp","workspace":"w","status":"idle","archived":false,
             "capabilities":{"start":true,"continue":false,"answer":false,"cancel":true,"attach":true,"reconnect":false,"archive":false,"change_model":true}},
            {"session_id":"s2","agent":"acp","workspace":"w","status":"idle","archived":false,
             "capabilities":{"start":false,"continue":true,"answer":true,"cancel":false,"attach":false,"reconnect":true,"archive":true,"change_model":false}}
        ],"access":{"start":true,"continue":true,"answer":true,"revoked":true,"harnesses":["acp"]}}"#).unwrap();
        assert_eq!(
            view.sessions[0].capability_lines(),
            [
                "Capacidades de la sesión · iniciar, cancelar, adjuntar, cambiar modelo",
                "No disponible · continuar, responder, reconectar, archivar",
            ]
        );
        assert_eq!(
            view.sessions[1].capability_lines(),
            [
                "Capacidades de la sesión · continuar, responder, reconectar, archivar",
                "No disponible · iniciar, cancelar, adjuntar, cambiar modelo",
            ]
        );
        assert_eq!(view.dot_permissions(), "Permisos de Dot · acceso revocado");
        assert_eq!(
            &view.doctor()[..2],
            ["Agentes disponibles · acp", "Permisos de Dot · acceso revocado"]
        );
    }

    #[test]
    fn missing_capabilities_are_unknown_and_legacy_rows_stay_readable() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[
            {"session_id":"s1","agent":"codex","workspace":"w","status":"idle","archived":false,
             "capabilities":{"continue":true,"answer":false,"attach":true}},
            {"session_id":"s2","agent":"codex","workspace":"w","status":"idle","archived":false}
        ]}"#).unwrap();
        assert_eq!(
            view.sessions[0].capability_lines(),
            [
                "Capacidades de la sesión · continuar, adjuntar",
                "No disponible · responder",
                "Capacidad sin confirmar · iniciar, cancelar, reconectar, archivar, cambiar modelo",
            ]
        );
        assert_eq!(
            view.sessions[1].capability_lines(),
            ["Capacidad sin confirmar · iniciar, continuar, responder, cancelar, adjuntar, reconectar, archivar, cambiar modelo"]
        );
        assert_eq!(view.dot_permissions(), "Permisos de Dot · sin información");
    }

    #[test]
    fn decodes_a_completion_receipt_and_keeps_legacy_snapshots_readable() {
        let snapshot: Snapshot = serde_json::from_str(
            r#"{"sessions":[],"confirmed_event":"evt_1","receipt":{"session_id":"session_1","turn_id":"turn_1","event_id":"evt_1"}}"#,
        ).unwrap();
        let receipt = snapshot.receipt.unwrap();
        assert_eq!(receipt.session_id, "session_1");
        assert_eq!(receipt.turn_id, "turn_1");
        assert_eq!(receipt.event_id, "evt_1");

        let legacy: Snapshot = serde_json::from_str(
            r#"{"sessions":[],"confirmed_event":"evt_legacy"}"#,
        ).unwrap();
        assert!(legacy.receipt.is_none());
        assert_eq!(legacy.doctor().last().unwrap(), "Último aviso confirmado en Dot · evt_legacy");
    }

    #[test]
    fn doctor_separates_permissions_and_callback_from_receipt() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[],"delivery":"callback_accepted","access":{"start":true,"continue":false,"answer":true,"revoked":false,"harnesses":["opencode"]}}"#).unwrap();
        assert_eq!(
            view.doctor(),
            [
                "Agentes disponibles · opencode",
                "Permisos de Dot · iniciar, responder",
                "Última entrega del Scheduler local · puede pertenecer a otra ruta",
                "Último callback aceptado",
                "Último aviso confirmado en Dot · sin constancia"
            ]
        );
    }

    #[test]
    fn history_keeps_native_authorship_and_pending_question() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[{
            "session_id":"s1","turn_id":"t1","agent":"opencode","workspace":"w","archived":true,"status":"waiting",
            "permission_pending":true,
            "messages":[{"author":"User","text":"Hola"},{"author":"Dot","text":"Revisa"},{"author":"Agent","text":"Listo"}],
            "question":{"id":"q1","questions":[{"question":"¿Continuar?","options":[{"label":"Sí"},{"label":"No"}]}],"status":"pending","answered_by":null}
        }]}"#).unwrap();
        assert_eq!(view.sessions[0].turn_id.as_deref(), Some("t1"));
        assert_eq!(
            view.sessions[0].conversation(),
            [
                "Tú · Hola",
                "Dot · Revisa",
                "Agente · Listo",
                "Permiso pendiente · revisa el agente local. Dot no puede aprobarlo.",
                "Pregunta q1 · pending",
                "¿Continuar?",
                "Opciones · Sí, No"
            ]
        );
    }
}
