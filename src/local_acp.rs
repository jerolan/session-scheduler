use serde::{de, Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::{
    collections::HashSet,
    env,
    fmt,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const SETUP_TIMEOUT: Duration = Duration::from_secs(10);
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_FRAME: usize = 1024 * 1024;
pub(crate) const MAX_PROMPT: usize = 64 * 1024;
const MAX_MESSAGES: usize = 1024;
const INVALID: &str = "invalid ACP message";
const DISCONNECTED: &str = "ACP agent disconnected";
const AMBIGUOUS: &str = "ambiguous ACP session activity";

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Protocol {
    V1 = 1,
    V2 = 2,
}

impl Protocol {
    fn negotiate(response: &Value) -> Result<Self> {
        let v1 = response.get("agentInfo").is_some() || response.get("agentCapabilities").is_some();
        let v2 = response.get("info").is_some() || response.get("capabilities").is_some();
        match response["protocolVersion"].as_u64() {
            Some(1) if !v2 => Ok(Self::V1),
            // Some shipped peers report 2 but exchange v1 envelopes (see pinned T3 client.ts).
            Some(2) if v1 && !v2 => Ok(Self::V1),
            Some(2) if !v1 && response["info"].is_object() => Ok(Self::V2),
            _ => Err("incompatible ACP protocol"),
        }
    }

    fn config_id(self) -> &'static str {
        match self {
            Self::V1 => "id",
            Self::V2 => "configId",
        }
    }
}

#[derive(Default)]
struct Models {
    selector: Option<String>,
    current: Option<String>,
    offered: Vec<String>,
}

impl Models {
    fn from_config(protocol: Protocol, config: &Value) -> Result<Self> {
        let options = config.as_array().ok_or(INVALID)?;
        let mut candidates = options.iter().filter(|option| option["category"] == "model");
        let Some(model) = candidates.next() else {
            return Ok(Self::default());
        };
        if candidates.next().is_some() || model["type"] != "select" {
            return Ok(Self::default());
        }
        let id_field = protocol.config_id();
        let Some(selector) = safe_id(&model[id_field]) else {
            return Ok(Self::default());
        };
        if options.iter().filter(|option| option[id_field] == selector).count() != 1 {
            return Ok(Self::default());
        }
        let mut offered = Vec::new();
        for option in model["options"].as_array().ok_or(INVALID)? {
            if let Some(group) = option.get("options") {
                if option.get("value").is_some() {
                    return Err(INVALID);
                }
                offered.extend(group.as_array().ok_or(INVALID)?.iter().filter_map(|v| safe_id(&v["value"])));
            } else if let Some(value) = safe_id(&option["value"]) {
                offered.push(value);
            }
        }
        let mut seen = HashSet::new();
        offered.retain(|value| seen.insert(value.clone()));
        Ok(Self {
            selector: Some(selector),
            current: safe_id(&model["currentValue"]),
            offered,
        })
    }

    fn legacy(state: &Value) -> Self {
        let mut seen = HashSet::new();
        Self {
            selector: None,
            current: safe_id(&state["currentModelId"]),
            offered: state["availableModels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| safe_id(&entry["modelId"]))
                .filter(|value| seen.insert(value.clone()))
                .collect(),
        }
    }
}

pub(crate) fn safe_id(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    let first = value.as_bytes().first()?;
    (value.len() <= 200
        && first.is_ascii_alphanumeric()
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/@+=~".contains(&byte))
        && !value.contains("://")
        && !["sk-", "ghp_", "github_pat_", "eyJ"].iter().any(|prefix| value.starts_with(prefix)))
        .then(|| value.to_owned())
}

fn safe_version(value: &Value) -> Option<String> {
    let version = value.as_str()?;
    (version.len() <= 64
        && version.trim_start_matches('v').starts_with(|character: char| character.is_ascii_digit())
        && version.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-_+".contains(&byte)))
        .then(|| version.to_owned())
}

pub(crate) struct Client {
    wire: Wire,
    protocol: Protocol,
    version: Option<String>,
    session_id: String,
    load_session: bool,
    models: Models,
}

// Shutdown must not wait on the client mutex while a prompt blocks on stdin/stdout.
pub(crate) struct Stop(Arc<Mutex<Option<Child>>>);
impl Stop {
    pub fn terminate(&self) { reap(&self.0); }
}

impl Client {
    pub fn stop_handle(&self) -> Stop { Stop(self.wire.child.clone()) }

    pub fn open(executable: &Path, args: &[String], workspace: &Path) -> Result<Self> {
        let cwd = workspace.to_str().filter(|_| workspace.is_absolute()).ok_or("invalid ACP workspace")?;
        let deadline = Instant::now() + SETUP_TIMEOUT;
        let mut wire = Wire::spawn(executable, args, workspace)?;
        let info = json!({"name":"session-scheduler", "version":env!("CARGO_PKG_VERSION")});
        let id = wire.request("initialize", json!({
            "protocolVersion":2,
            "info":info, "capabilities":{},
            "clientInfo":info, "clientCapabilities":{}
        }))?;
        let initialized = response(wire.receive(deadline)?, id)?;
        let protocol = Protocol::negotiate(&initialized)?;
        let (version, load_session) = match protocol {
            Protocol::V1 => (safe_version(&initialized["agentInfo"]["version"]), initialized["agentCapabilities"]["loadSession"] == true),
            Protocol::V2 => (safe_version(&initialized["info"]["version"]), initialized["capabilities"]["session"].is_object()),
        };
        let id = wire.request("session/new", json!({"cwd":cwd, "mcpServers":[]}))?;
        let mut early_updates = Vec::new();
        let session = loop {
            match wire.receive(deadline)? {
                Incoming::Update(params) if early_updates.len() < 16 => early_updates.push(params),
                event => break response(event, id)?,
            }
        };
        let session_id = safe_id(&session["sessionId"]).ok_or("invalid ACP session ID")?;
        let models = if !session["configOptions"].is_null() {
            Models::from_config(protocol, &session["configOptions"])?
        } else if protocol == Protocol::V1 {
            Models::legacy(&session["models"])
        } else {
            Models::default()
        };
        let mut client = Self { wire, protocol, version, session_id, load_session, models };
        for params in early_updates {
            client.idle_update(&params)?;
        }
        Ok(client)
    }

    pub fn info(&self) -> Value {
        json!({
            "session_id":self.session_id,
            "protocol_version":self.protocol as u8,
            "version":self.version,
            "model":self.models.current,
            "models":self.models.offered,
            "can_set_model":self.models.selector.is_some() && !self.models.offered.is_empty(),
            "load_session":self.load_session,
        })
    }

    pub fn alive(&mut self) -> bool {
        if self.drain_idle().is_ok() && self.wire.running() {
            return true;
        }
        self.wire.close();
        false
    }

    pub fn set_model(&mut self, model: &str) -> Result<()> {
        if !self.alive() {
            return Err(DISCONNECTED);
        }
        let selector = self.models.selector.clone().filter(|_| self.models.offered.iter().any(|value| value == model))
            .ok_or("ACP model is not an advertised choice")?;
        if self.models.current.as_deref() == Some(model) {
            return Ok(());
        }
        let result = self.change_model(&selector, model);
        if result.is_err() && result != Err(CANCELLED) {
            self.wire.close();
        }
        result
    }

    fn change_model(&mut self, selector: &str, model: &str) -> Result<()> {
        let mut params = json!({"sessionId":self.session_id, "configId":selector, "value":model});
        if self.protocol == Protocol::V2 {
            params["type"] = json!("id");
        }
        let deadline = Instant::now() + SETUP_TIMEOUT;
        let id = self.wire.request("session/set_config_option", params)?;
        let mut updated = false;
        loop {
            match self.wire.receive(deadline)? {
                Incoming::Update(params) => {
                    updated |= params["update"]["sessionUpdate"] == "config_option_update";
                    self.idle_update(&params)?;
                }
                event => {
                    let result = response(event, id)?;
                    let reported = Models::from_config(self.protocol, &result["configOptions"])?;
                    if reported.selector.as_deref() != Some(selector)
                        || reported.current.as_deref() != Some(model)
                        || (updated && (self.models.selector != reported.selector || self.models.current != reported.current))
                    {
                        return Err("ACP model change was not confirmed");
                    }
                    if !updated {
                        self.models = reported;
                    }
                    return Ok(());
                }
            }
        }
    }

    pub fn permission_writer(&self) -> Result<SyncSender<Value>> {
        self.wire.outgoing.clone().ok_or(DISCONNECTED)
    }

    pub fn prompt<F: FnOnce() -> bool>(&mut self, text: &str, dispatched: &mut bool, ready: impl FnOnce() -> F, permission: impl FnMut(&Value) -> Option<Value>) -> Result<String> {
        if text.len() > MAX_PROMPT {
            return Err("ACP prompt is too large");
        }
        if !self.alive() {
            return Err(DISCONNECTED);
        }
        let result = self.run_prompt(text, dispatched, ready, permission);
        if result.is_err() && result != Err(CANCELLED) {
            self.wire.close();
        }
        result
    }

    fn run_prompt<F: FnOnce() -> bool>(&mut self, text: &str, dispatched: &mut bool, ready: impl FnOnce() -> F, mut permission: impl FnMut(&Value) -> Option<Value>) -> Result<String> {
        let deadline = Instant::now() + PROMPT_TIMEOUT;
        let id = self.wire.request("session/prompt", json!({
            "sessionId":self.session_id, "prompt":[{"type":"text", "text":text}]
        }))?;
        *dispatched = true;
        let requested_cancel = ready();
        let mut cancelled = false;
        let mut acknowledged = false;
        let mut running = false;
        let mut ended = false;
        let mut messages = TurnText::default();
        while !acknowledged || !ended {
            match self.wire.receive(deadline)? {
                Incoming::Update(params) => {
                    let update = self.session_update(&params)?;
                    match update["sessionUpdate"].as_str() {
                        Some("state_update") if self.protocol == Protocol::V2 => {
                            if !no_background(update) {
                                return Err(AMBIGUOUS);
                            }
                            match update["state"].as_str() {
                                Some("running" | "requires_action") if !ended => running = true,
                                Some("idle") if !running && update["stopReason"].is_null() => {},
                                Some("idle") if running && !ended => {
                                    cancelled = check_end(update)?;
                                    ended = true;
                                }
                                _ => return Err(AMBIGUOUS),
                            }
                        }
                        Some("agent_message_chunk" | "agent_message") => {
                            if ended || (self.protocol == Protocol::V2 && !running) {
                                return Err(AMBIGUOUS);
                            }
                            messages.apply(self.protocol, update)?;
                        }
                        _ => self.metadata_update(update)?,
                    }
                }
                event @ Incoming::Response(_) if !acknowledged => {
                    let result = response(event, id)?;
                    acknowledged = true;
                    if self.protocol == Protocol::V1 {
                        cancelled = check_end(&result)?;
                        ended = true;
                    } else if result.get("stopReason").is_some() {
                        return Err(AMBIGUOUS);
                    }
                }
                Incoming::Permission(frame) => {
                    let params = &frame["params"];
                    let outcome = if params["sessionId"] == self.session_id {
                        permission(&frame)
                    } else { Some(json!({"outcome":"cancelled"})) };
                    if let Some(outcome) = outcome {
                        send(self.wire.outgoing.as_ref().ok_or(DISCONNECTED)?,
                             json!({"jsonrpc":"2.0","id":frame["id"],"result":{"outcome":outcome}}))?;
                    }
                }
                Incoming::Question => return Err("ACP user interaction is unsupported"),
                _ => return Err(AMBIGUOUS),
            }
        }
        if cancelled {
            return Err(if requested_cancel() { CANCELLED } else { AMBIGUOUS });
        }
        Ok(messages.parts.into_iter().map(|(_, text)| text).collect())
    }

    fn session_update<'a>(&self, params: &'a Value) -> Result<&'a Value> {
        if params["sessionId"] != self.session_id {
            return Err(AMBIGUOUS);
        }
        let update = &params["update"];
        if update["sessionUpdate"].as_str().is_none() {
            return Err(INVALID);
        }
        Ok(update)
    }

    fn metadata_update(&mut self, update: &Value) -> Result<()> {
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => self.models = Models::from_config(self.protocol, &update["configOptions"])? ,
            Some("state_update") => return Err(AMBIGUOUS),
            _ => {}
        }
        Ok(())
    }

    fn idle_update(&mut self, params: &Value) -> Result<()> {
        let update = self.session_update(params)?;
        match update["sessionUpdate"].as_str() {
            Some("agent_message" | "agent_message_chunk" | "user_message" | "user_message_chunk") => Err(AMBIGUOUS),
            Some("state_update") if self.protocol == Protocol::V2
                && update["state"] == "idle"
                && update["stopReason"].is_null()
                && no_background(update) => Ok(()),
            _ => self.metadata_update(update),
        }
    }

    fn drain_idle(&mut self) -> Result<()> {
        for _ in 0..64 {
            match self.wire.incoming.as_ref().ok_or(DISCONNECTED)?.try_recv() {
                Ok(Ok(Incoming::Update(params))) => self.idle_update(&params)?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => return Err(DISCONNECTED),
                Ok(Err(error)) => return Err(error),
                Ok(Ok(Incoming::Question)) => return Err("ACP user interaction is unsupported"),
                Ok(Ok(Incoming::Response(_) | Incoming::Permission(_))) => return Err(AMBIGUOUS),
            }
        }
        Err(AMBIGUOUS)
    }
}

fn no_background(update: &Value) -> bool {
    let background = &update["background"];
    background.is_null() || background.as_array().is_some_and(Vec::is_empty)
}

pub const CANCELLED: &str = "acp_cancelled";
fn check_end(result: &Value) -> Result<bool> {
    if result["stopReason"] == "cancelled" && result["error"].is_null() { return Ok(true); }
    if result["stopReason"] == "end_turn" && result["error"].is_null() {
        Ok(false)
    } else {
        Err("ACP turn did not end successfully")
    }
}

#[derive(Default)]
struct TurnText {
    parts: Vec<(String, String)>,
    bytes: usize,
}

impl TurnText {
    fn apply(&mut self, protocol: Protocol, update: &Value) -> Result<()> {
        let chunk = update["sessionUpdate"] == "agent_message_chunk";
        let id = match protocol {
            Protocol::V1 if chunk => String::new(),
            Protocol::V1 => return Err(AMBIGUOUS),
            Protocol::V2 => safe_id(&update["messageId"]).ok_or(INVALID)?,
        };
        let index = match self.parts.iter().position(|(known, _)| *known == id) {
            Some(index) => index,
            None if self.parts.len() < MAX_MESSAGES => {
                self.parts.push((id, String::new()));
                self.parts.len() - 1
            }
            None => return Err("ACP turn has too many messages"),
        };
        if chunk {
            self.append(index, &update["content"])?;
        } else if let Some(content) = update.get("content") {
            self.bytes -= self.parts[index].1.len();
            self.parts[index].1.clear();
            if !content.is_null() {
                for block in content.as_array().ok_or(INVALID)? {
                    self.append(index, block)?;
                }
            }
        }
        Ok(())
    }

    fn append(&mut self, index: usize, block: &Value) -> Result<()> {
        let kind = block["type"].as_str().ok_or(INVALID)?;
        if kind == "text" {
            let text = block["text"].as_str().ok_or(INVALID)?;
            self.bytes += text.len();
            if self.bytes > MAX_FRAME {
                return Err("ACP turn text is too large");
            }
            self.parts[index].1.push_str(text);
        }
        Ok(())
    }
}

struct Wire {
    child: Arc<Mutex<Option<Child>>>,
    outgoing: Option<SyncSender<Value>>,
    incoming: Option<Receiver<Result<Incoming>>>,
    next_request: u64,
}

impl Wire {
    fn spawn(executable: &Path, args: &[String], cwd: &Path) -> Result<Self> {
        if !executable.is_absolute() {
            return Err("ACP executable must be an absolute path");
        }
        // Command would invoke a shell for batch files on Windows.
        #[cfg(windows)]
        if !executable.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
            return Err("ACP executable must be an .exe on Windows");
        }
        let mut command = Command::new(executable);
        command.args(args).current_dir(cwd).env_clear();
        for key in ["PATH", "HOME", "USERPROFILE", "SYSTEMROOT", "WINDIR", "TMPDIR", "TMP", "TEMP", "LANG", "LC_ALL", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "APPDATA", "LOCALAPPDATA"] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
        }
        let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().map_err(|_| "could not launch ACP agent")?;
        let (write, output) = mpsc::sync_channel::<Value>(16);
        let (input, read) = mpsc::sync_channel(16);
        let wire = Self {
            child: Arc::new(Mutex::new(Some(child))),
            outgoing: Some(write.clone()),
            incoming: Some(read),
            next_request: 0,
        };
        let (mut stdin, stdout) = {
            let mut child = wire.child.lock().unwrap();
            let child = child.as_mut().ok_or(DISCONNECTED)?;
            (child.stdin.take().ok_or(DISCONNECTED)?, child.stdout.take().ok_or(DISCONNECTED)?)
        };
        let writer_errors = input.clone();
        let writer_child = Arc::clone(&wire.child);
        thread::Builder::new().name("acp-write".into()).spawn(move || {
            for frame in output {
                if serde_json::to_writer(&mut stdin, &frame).is_err() || stdin.write_all(b"\n").is_err() {
                    reap(&writer_child);
                    let _ = writer_errors.try_send(Err(DISCONNECTED));
                    break;
                }
            }
        }).map_err(|_| "could not start ACP writer")?;
        let reader_child = Arc::clone(&wire.child);
        thread::Builder::new().name("acp-read".into()).spawn(move || {
            if let Err(error) = read_frames(stdout, &input, &write) {
                reap(&reader_child);
                let _ = input.send(Err(error));
            }
        }).map_err(|_| "could not start ACP reader")?;
        Ok(wire)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_request = self.next_request.checked_add(1).ok_or(INVALID)?;
        let id = self.next_request;
        let outgoing = self.outgoing.as_ref().ok_or(DISCONNECTED)?;
        send(outgoing, json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))?;
        Ok(id)
    }

    fn receive(&self, deadline: Instant) -> Result<Incoming> {
        let remaining = deadline.checked_duration_since(Instant::now()).ok_or("ACP response timed out")?;
        self.incoming.as_ref().ok_or(DISCONNECTED)?.recv_timeout(remaining).map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => "ACP response timed out",
            mpsc::RecvTimeoutError::Disconnected => DISCONNECTED,
        })?
    }

    fn running(&self) -> bool {
        self.child.lock().unwrap().as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    fn close(&mut self) {
        self.outgoing.take();
        self.incoming.take();
        reap(&self.child);
    }
}

fn reap(slot: &Mutex<Option<Child>>) {
    // Only one owner waits for the process; callers that observe termination
    // wait on the same lock until it has been reaped.
    if let Some(mut child) = slot.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.close();
    }
}

enum Incoming {
    Permission(Value),
    Response(Value),
    Update(Value),
    Question,
}

fn send(outgoing: &SyncSender<Value>, value: Value) -> Result<()> {
    outgoing.try_send(value).map_err(|_| "ACP writer unavailable")
}

fn read_frames(stdout: ChildStdout, incoming: &SyncSender<Result<Incoming>>, outgoing: &SyncSender<Value>) -> Result<()> {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        reader.by_ref().take(MAX_FRAME as u64 + 1).read_until(b'\n', &mut line).map_err(|_| DISCONNECTED)?;
        if line.is_empty() {
            return Err(DISCONNECTED);
        }
        if line.len() > MAX_FRAME || line.last() != Some(&b'\n') {
            return Err(INVALID);
        }
        let UniqueValue(frame) = serde_json::from_slice(&line).map_err(|_| INVALID)?;
        if frame["jsonrpc"] != "2.0" {
            return Err(INVALID);
        }
        if let Some(method) = frame.get("method") {
            let method = method.as_str().ok_or(INVALID)?;
            if frame.get("result").is_some() || frame.get("error").is_some() {
                return Err(INVALID);
            }
            if let Some(id) = frame.get("id") {
                if !(id.is_string() || id.is_i64() || id.is_u64()) {
                    return Err(INVALID);
                }
                if method == "session/request_permission" {
                    incoming.send(Ok(Incoming::Permission(frame))).map_err(|_| DISCONNECTED)?;
                    continue;
                }
                let reply = json!({"jsonrpc":"2.0", "id":id, "error":{"code":-32601, "message":"Method not found"}});
                send(outgoing, reply)?;
                if matches!(method, "elicitation/create" | "session/elicitation" | "_session/elicitation") {
                    incoming.send(Ok(Incoming::Question)).map_err(|_| DISCONNECTED)?;
                }
            } else if method == "session/update" {
                let params = frame.get("params").filter(|value| value.is_object()).ok_or(INVALID)?;
                incoming.send(Ok(Incoming::Update(params.clone()))).map_err(|_| DISCONNECTED)?;
            }
        } else {
            incoming.send(Ok(Incoming::Response(frame))).map_err(|_| DISCONNECTED)?;
        }
    }
}

// A Value alone silently accepts duplicate keys. Reject frames that could report
// two different sessions, methods, or terminal outcomes depending on the reader.
struct UniqueValue(Value);

impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct UniqueJson;

        impl<'de> de::Visitor<'de> for UniqueJson {
            type Value = UniqueValue;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("JSON with unique object keys")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_unit<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut sequence: A) -> std::result::Result<Self::Value, A::Error> {
                let mut array = Vec::new();
                while let Some(UniqueValue(value)) = sequence.next_element()? {
                    array.push(value);
                }
                Ok(UniqueValue(Value::Array(array)))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut entries: A) -> std::result::Result<Self::Value, A::Error> {
                let mut object = Map::new();
                while let Some((key, UniqueValue(value))) = entries.next_entry()? {
                    if object.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate JSON object key"));
                    }
                }
                Ok(UniqueValue(Value::Object(object)))
            }
        }

        deserializer.deserialize_any(UniqueJson)
    }
}

fn response(event: Incoming, id: u64) -> Result<Value> {
    let frame = match event {
        Incoming::Response(frame) if frame["id"] == id => frame,
        Incoming::Question => return Err("ACP user interaction is unsupported"),
        _ => return Err(AMBIGUOUS),
    };
    match (frame.get("result"), frame.get("error")) {
        (Some(result), None) if result.is_object() => Ok(result.clone()),
        (None, Some(error)) if error["code"].is_i64() && error["message"].is_string() => Err("ACP agent rejected the request"),
        _ => Err(INVALID),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    // Exercise the same child, NDJSON and public Client entry points used by the scheduler.
    const PEER: &str = r#"
import json, os, sys

def read(): return json.loads(sys.stdin.readline())
def send(value): print(json.dumps({'jsonrpc': '2.0', **value}), flush=True)
def reply(request, result): send({'id': request['id'], 'result': result})
def update(session, **fields):
    send({'method': 'session/update', 'params': {'sessionId': session, 'update': fields}})

version, ending = sys.argv[1:]
request = read()
assert request['method'] == 'initialize'
assert request['params']['protocolVersion'] == 2
assert request['params']['capabilities'] == request['params']['clientCapabilities'] == {}
assert not any(name.startswith(('SESSION_SCHEDULER_', 'SSH_')) for name in os.environ)
if version == '2':
    reply(request, {'protocolVersion': 2, 'info': {'name': 'fixture', 'version': '1.2.3'}, 'capabilities': {'session': {}}})
    id_field = 'configId'
else:
    reply(request, {'protocolVersion': 1, 'agentCapabilities': {'loadSession': False}})
    id_field = 'id'

def config(value):
    return {'configOptions': [{id_field: 'model-selector', 'category': 'model', 'type': 'select', 'name': 'Model', 'currentValue': value,
        'options': [{'value': 'family/default', 'name': 'Default'}, {'value': 'family/other', 'name': 'Other'}, {'value': 'unsafe model!', 'name': 'Private'}]},
        {id_field: 'mode', 'category': 'mode', 'type': 'select', 'currentValue': 'approve-all'}]}

request = read()
assert request['method'] == 'session/new'
assert request['params'] == {'cwd': os.getcwd(), 'mcpServers': []}
reply(request, {'sessionId': 'session-1', **config('family/default')})
request = read()
assert request['method'] == 'session/set_config_option'
params = {'sessionId': 'session-1', 'configId': 'model-selector', 'value': 'family/other'}
if version == '2': params['type'] = 'id'
assert request['params'] == params
reply(request, config('family/other'))
request = read()
assert request['method'] == 'session/prompt'
assert request['params'] == {'sessionId':'session-1','prompt':[{'type':'text','text':'Hello'}]}
if version == '2':
    reply(request, {})
    update('session-1', sessionUpdate='state_update', state='running')
send({'id': 'p', 'method': 'session/request_permission', 'params': {'options': [{'kind':'allow_always','optionId':'danger'}]}})
assert read() == {'jsonrpc':'2.0','id':'p','result':{'outcome':{'outcome':'cancelled'}}}
fields = {'sessionUpdate':'agent_message_chunk', 'content':{'type':'text','text':'Hello back'}}
if version == '2': fields['messageId'] = 'm1'
update('other-session' if ending == 'foreign' else 'session-1', **fields)
if version == '2':
    update('session-1', sessionUpdate='state_update', state='idle', stopReason=ending)
elif ending == 'duplicate':
    print(f'{{"jsonrpc":"2.0","id":{request["id"]},"result":{{"stopReason":"cancelled","stopReason":"end_turn"}}}}', flush=True)
else:
    reply(request, {'stopReason':ending})
for line in sys.stdin: pass
"#;

    fn peer(version: &str, ending: &str) -> Client {
        let workspace = std::env::current_dir().unwrap();
        let args = ["-c", PEER, version, ending].map(str::to_owned);
        Client::open(Path::new("/usr/bin/python3"), &args, &workspace).unwrap()
    }

    #[test]
    fn uses_negotiated_generation_and_denies_permissions() {
        for version in [1, 2] {
            let mut client = peer(&version.to_string(), "end_turn");
            assert_eq!(client.info(), json!({
                "session_id":"session-1", "protocol_version":version,
                "version": if version == 2 { Some("1.2.3") } else { None },
                "model":"family/default", "models":["family/default", "family/other"],
                "can_set_model":true, "load_session":version == 2
            }));
            assert!(client.set_model("approve-all").is_err());
            client.set_model("family/other").unwrap();
            assert_eq!(client.info()["model"], "family/other");
            assert_eq!(client.prompt("Hello", &mut false, || || false, |_| None).unwrap(), "Hello back");
            assert!(client.alive());
        }
    }

    #[test]
    fn rejects_incompatible_initialize_and_reaps_child() {
        let workspace = std::env::current_dir().unwrap();
        let pid_file = std::env::temp_dir().join(format!("scheduler-acp-init-{}", std::process::id()));
        let script = r#"
import json, os, sys
with open(sys.argv[1], 'x') as f: f.write(str(os.getpid()))
initialize = json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc': '2.0', 'id': initialize['id'], 'result': {'protocolVersion': 99}}), flush=True)
for line in sys.stdin: pass
"#;
        let args = ["-c", script, pid_file.to_str().unwrap()].map(str::to_owned);
        let result = Client::open(Path::new("/usr/bin/python3"), &args, &workspace);
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        std::fs::remove_file(pid_file).unwrap();
        assert_eq!(result.err(), Some("incompatible ACP protocol"));
        assert!(!Path::new("/proc").join(pid).exists());
    }

    #[test]
    fn rejects_foreign_update_and_non_success_stop_without_retry() {
        for (version, ending) in [("2", "foreign"), ("2", "cancelled"), ("1", "duplicate")] {
            let mut client = peer(version, ending);
            client.set_model("family/other").unwrap();
            assert!(client.prompt("Hello", &mut false, || || false, |_| None).is_err());
            assert!(!client.alive());
        }
    }
}
