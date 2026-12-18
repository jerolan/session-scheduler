use serde::Deserialize;

#[derive(Deserialize)]
pub struct Session {
    pub session_id: String,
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
    delivery: Option<String>,
    confirmed_event: Option<String>,
    access: Option<Access>,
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
        if let Some(c) = &self.capabilities {
            let unavailable = available(
                &[
                    (!c.r#continue, "continuar"),
                    (!c.answer, "responder"),
                    (!c.attach, "reconectar"),
                ],
                "",
            );
            if !unavailable.is_empty() {
                lines.push(format!("No disponible · {unavailable}"));
            }
        }
        lines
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
    pub fn doctor(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(access) = &self.access {
            let harnesses = if access.harnesses.is_empty() {
                "ninguno".into()
            } else {
                access.harnesses.join(", ")
            };
            lines.push(format!("Agentes disponibles · {harnesses}"));
            let permissions = if access.revoked {
                "acceso revocado".into()
            } else {
                available(
                    &[
                        (access.start, "iniciar"),
                        (access.r#continue, "continuar"),
                        (access.answer, "responder"),
                    ],
                    "solo lectura",
                )
            };
            lines.push(format!("Permisos de Dot · {permissions}"));
        } else {
            lines.push("Permisos de Dot · sin información".into());
        }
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

#[derive(Deserialize)]
struct Capabilities {
    r#continue: bool,
    answer: bool,
    attach: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_operations_and_revocation_are_explicit() {
        let view: Snapshot = serde_json::from_str(r#"{"sessions":[{"session_id":"s","agent":"codex","workspace":"w","status":"idle","archived":false,"capabilities":{"continue":true,"answer":false,"attach":true}}],"access":{"start":true,"continue":true,"answer":true,"revoked":true,"harnesses":[]}}"#).unwrap();
        assert_eq!(
            view.sessions[0].conversation(),
            ["No disponible · responder"]
        );
        assert!(
            view.doctor()
                .contains(&"Permisos de Dot · acceso revocado".to_owned())
        );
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
            "session_id":"s1","agent":"opencode","workspace":"w","archived":true,"status":"waiting",
            "messages":[{"author":"User","text":"Hola"},{"author":"Dot","text":"Revisa"},{"author":"Agent","text":"Listo"}],
            "question":{"id":"q1","questions":[{"question":"¿Continuar?","options":[{"label":"Sí"},{"label":"No"}]}],"status":"pending","answered_by":null}
        }]}"#).unwrap();
        assert_eq!(
            view.sessions[0].conversation(),
            [
                "Tú · Hola",
                "Dot · Revisa",
                "Agente · Listo",
                "Pregunta q1 · pending",
                "¿Continuar?",
                "Opciones · Sí, No"
            ]
        );
    }
}
