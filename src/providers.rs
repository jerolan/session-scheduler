//! A provider is selected once, before admitting a turn. An explicitly configured
//! but broken native transport must never silently select a legacy ACP command.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider { Codex, Opencode, Claude, Acp }

#[derive(Default, Serialize)]
pub(crate) struct Capabilities {
    pub start: bool,
    #[serde(rename = "continue")]
    pub follow: bool,
    pub answer: bool,
    pub attach: bool,
    pub reconnect: bool,
    pub cancel: bool,
    pub steer: bool,
    pub archive: bool,
    pub change_model: bool,
}

impl Provider {
    pub fn parse(value: &Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }

    pub fn configured(self) -> bool {
        match self {
            Self::Codex => codex::configured(),
            Self::Opencode => v2::configured(),
            Self::Claude => claude::configured(),
            Self::Acp => local::command().is_some(),
        }
    }

    pub fn legacy(self) -> Option<AgentKind> {
        match self {
            Self::Codex if env::var_os("SESSION_SCHEDULER_CODEX_COMMAND").is_none() => Some(AgentKind::Codex),
            Self::Opencode if env::var_os("SESSION_SCHEDULER_V2_URL").is_none()
                && env::var_os("SESSION_SCHEDULER_V2_PASSWORD").is_none() => Some(AgentKind::OpenCode),
            _ => None,
        }
    }

    pub fn capabilities(self) -> Capabilities {
        let mut caps = Capabilities { start: true, follow: true, ..Default::default() };
        match self {
            Self::Codex => { caps.steer = true; caps.attach = true; caps.reconnect = true; }
            Self::Opencode => { caps.steer = true; caps.answer = access::managed(); caps.reconnect = true; }
            Self::Claude => caps.answer = claude::configured(),
            Self::Acp => caps.follow = false, // granted only to a negotiated, live session
        }
        caps
    }

    pub fn catalog(clients: &local::Pool) -> Vec<Value> {
        [Self::Codex, Self::Opencode, Self::Claude, Self::Acp].into_iter()
            .filter(|p| *p != Self::Acp || p.configured())
            .map(|p| {
                let (adapter, verification) = match p {
                    Self::Codex => ("app-server", "observed"),
                    Self::Opencode => ("api-v2", "observed"),
                    Self::Claude => ("agent-sdk", "unverified"),
                    Self::Acp => ("acp-stdio", "unverified"),
                };
                let negotiated = p == Self::Acp;
                let version = if negotiated { local::version(clients) } else { None };
                let model = if negotiated { "negotiated" } else { "unsupported" };
                let reads: &[&str] = match p {
                    Self::Codex => &["model", "effort"],
                    Self::Acp => &["model"],
                    _ => &[],
                };
                let caps = p.capabilities();
                let mut evidence = json!(caps);
                for (name, value) in evidence.as_object_mut().unwrap() {
                    *value = json!(if negotiated && matches!(name.as_str(), "continue" | "change_model") {
                        "negotiated"
                    } else if *value != true { "unsupported" }
                    else if name == "reconnect" { "contract" }
                    else { verification });
                }
                let writes = json!({"model":model,"effort":"unsupported","mode":"unsupported",
                    "additional_context":"unsupported"});
                json!({"agent":p,"adapter":adapter,"configured":p.configured(),
                    "version":version,"verification":verification,"capabilities":caps,"evidence":evidence,
                    "options":{"read":reads,"start":writes,"continue":writes,
                        "during_turn":"unsupported","omitted":"inherit"}})
            }).collect()
    }
}

// Project just the identifiers whose semantics the adapter has verified. In
// particular, do not publish the resume baseline or provider environment.
pub fn public_session(row: &mut Value) {
    row["capabilities"]["steer"] = json!(row["native_adapter"] == true && Provider::parse(&row["agent"]).is_some_and(|p| p.capabilities().steer));
    if row["native_adapter"] == true && row["agent"] != "acp" {
        let settings = &row["native_settings"];
        row["effective_options"] = json!({"model":local_acp::safe_id(&settings["model"]),
            "effort":local_acp::safe_id(&settings["reasoningEffort"]),"mode":null});
    }
    if let Some(fields) = row.as_object_mut() {
        for private in ["receipts", "queue", "requests", "question_event_pending", "native_settings", "codex_created"] {
            fields.remove(private);
        }
    }
}

// The grant and the provider contract are separate gates. A grant alone
// cannot turn an unsupported provider action into a dispatch.
pub fn supports(row: &Value, name: &str) -> bool {
    let Some(provider) = Provider::parse(&row["agent"]) else {
        return matches!(name, "inspect_session" | "confirm_event");
    };
    let caps = provider.capabilities();
    match name {
        "cancel_turn" => caps.cancel,
        "archive_session" => caps.archive,
        "answer_question" => caps.answer,
        "reconnect_session" => caps.reconnect,
        "reconcile_session" => false,
        // Retry lookup precedes the live lease check in native_turn.
        "follow_up" => caps.follow || provider == Provider::Acp,
        _ => true,
    }
}

pub fn validate(name: &str, args: &Value, local: bool) -> bool {
    let allowed: &[&str] = match name {
        "delegate" => &["agent","workspace","prompt","runtimeMode","request_id","options"],
        "follow_up" => &["mode","clientRequestId","session_id","turn_id","prompt","runtimeMode","request_id","options"],
        "import_session" => &["agent","workspace","native_session_id"],
        _ => return true,
    };
    if local && args["prompt"].as_str().is_some_and(|v| v.len() > local_acp::MAX_PROMPT) {
        return false;
    }
    args.as_object().is_some_and(|fields| fields.keys().all(|k| allowed.contains(&k.as_str())))
        && args.get("options").is_none_or(|v| v.as_object().is_some_and(|opts|
            opts.is_empty() || (local && opts.len() == 1 && local_acp::safe_id(&v["model"]).is_some())))
}
