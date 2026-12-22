use crate::state_files::{StateFile, StateFiles};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env,
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    time::Duration,
};
use url::Url;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub(super) enum TurnEvent {
    #[default]
    Completed,
    RecoveryRequired,
    QuestionAsked,
    QuestionResolved,
    ApprovalRequested,
    QueuePaused,
}

impl TurnEvent {
    fn name(self) -> &'static str {
        match self {
            Self::Completed => "turn.completed",
            Self::QueuePaused => "queue.paused",
            Self::RecoveryRequired => "turn.recovery_required",
            Self::QuestionAsked => "question.asked",
            Self::QuestionResolved => "question.resolved",
            Self::ApprovalRequested => "approval.requested",
        }
    }

    fn catalog_entry(self, description: &str) -> Value {
        let detail = match self {
            Self::QuestionAsked | Self::QuestionResolved | Self::ApprovalRequested => "request_id",
            _ => "reason",
        };
        json!({
            "name": self.name(), "description": description, "delivery": ["webhook"],
            "inputSchema": {"type":"object","properties":{"session_id":{"type":"string","pattern":"^[a-zA-Z0-9_-]{1,128}$"}},"additionalProperties":false},
            "payloadSchema": {"type":"object","properties":{
                "session_id":{"type":"string"},"turn_id":{"type":"string"},(detail):{"type":"string"}
            },"required":["session_id","turn_id",detail],"additionalProperties":false}
        })
    }
}

const MAX_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const ROTATION_SECONDS: i64 = 300;
const VERIFICATION_SECONDS: i64 = 3600;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    session_id: String,
    turn_id: String,
    event_id: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum AcceptedEvent {
    Completion(Receipt),
    Legacy(String, String),
}

impl AcceptedEvent {
    fn matches(&self, session: &str, event: &str) -> bool {
        match self {
            Self::Completion(receipt) => receipt.session_id == session && receipt.event_id == event,
            Self::Legacy(session_id, event_id) => session_id == session && event_id == event,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Subscription {
    #[serde(default)]
    event: TurnEvent,
    id: String,
    account: String,
    url: String,
    secret: String,
    expires: DateTime<Utc>,
    old_secret: Option<String>,
    old_secret_until: Option<DateTime<Utc>>,
    #[serde(default)]
    verified_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    delivered_questions: HashSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    accepted: Vec<AcceptedEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    confirmed: Option<(DateTime<Utc>, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt: Option<(DateTime<Utc>, Receipt)>,
}

#[cfg(windows)]
mod subscription_secrets {
    use super::{io, secret_key, Engine, StateFiles, Subscription, STANDARD};

    const DPAPI_PREFIX: &str = "dpapi:";

    fn protect(secret: &str) -> io::Result<String> {
        let mut plaintext = secret.as_bytes().to_vec();
        let bytes = StateFiles::protect_for_current_user(&mut plaintext)?;
        Ok(format!("{DPAPI_PREFIX}{}", STANDARD.encode(bytes)))
    }

    fn unprotect(secret: &mut String) -> io::Result<bool> {
        let invalid = || {
            io::Error::new(io::ErrorKind::InvalidData, "invalid Windows subscription secret")
        };
        let legacy = match secret.strip_prefix(DPAPI_PREFIX) {
            Some(encoded) => {
                let mut bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
                let plaintext = StateFiles::unprotect_for_current_user(&mut bytes)
                    .map_err(|error| {
                        io::Error::other(format!(
                            "could not decrypt Windows subscription secret: {error}"
                        ))
                    })?;
                *secret = String::from_utf8(plaintext).map_err(|_| invalid())?;
                false
            }
            None => true,
        };
        // Legacy plaintext has a distinct whsec_ format. Reject all other values.
        secret_key(secret).ok_or_else(invalid)?;
        Ok(legacy)
    }

    pub(super) fn encrypt(subscriptions: &mut [Subscription]) -> io::Result<()> {
        for sub in subscriptions {
            sub.secret = protect(&sub.secret)?;
            sub.old_secret = sub.old_secret.as_deref().map(protect).transpose()?;
        }
        Ok(())
    }

    pub(super) fn decrypt(subscriptions: &mut [Subscription]) -> io::Result<bool> {
        let mut legacy = false;
        for sub in subscriptions {
            legacy |= unprotect(&mut sub.secret)?;
            if let Some(old_secret) = &mut sub.old_secret {
                legacy |= unprotect(old_secret)?;
            }
        }
        Ok(legacy)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct PendingEvent {
    // Only this process's first delivery pass holds quit. ADR 0002 owns retries.
    #[serde(skip)]
    first_pass: Arc<AtomicBool>,
    #[serde(default)]
    event: TurnEvent,
    subscription_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant: Option<String>,
    event_id: String,
    timestamp: String,
    session_id: String,
    turn_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
}

impl PendingEvent {
    fn body(&self) -> Value {
        let mut data = json!({"session_id":self.session_id,"turn_id":self.turn_id});
        if let Some(request) = &self.request_id {
            data["request_id"] = json!(request);
        } else {
            data["reason"] = json!(self.reason);
        }
        json!({
            "eventId": self.event_id,
            "name": self.event.name(),
            "timestamp": self.timestamp,
            "data": data,
            "cursor": null,
        })
    }
}

struct PendingEvents {
    entries: Vec<PendingEvent>,
    publish_after_sync: Vec<Box<dyn FnOnce() + Send>>,
}

type RevokedGrants = HashMap<String, HashSet<String>>;

pub struct Events {
    account: String,
    state: StateFiles,
    callback: Option<String>,
    callback_host: Option<String>,
    ip: Option<IpAddr>,
    loopback: bool,
    delivery_port: Option<u16>,
    pub(crate) last_delivery: Mutex<Option<&'static str>>,
    subscriptions: Mutex<Vec<Subscription>>,
    revoked_grants: Mutex<RevokedGrants>,
    delivery: Mutex<()>,
    pending: Mutex<PendingEvents>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn invalid() -> Value {
    json!({"code":-32602,"message":"Invalid params"})
}
fn callback_error(reason: &str) -> Value {
    json!({"code":-32015,"message":"CallbackEndpointError","data":{"reason":reason}})
}
fn secret_key(secret: &str) -> Option<Vec<u8>> {
    let key = STANDARD.decode(secret.strip_prefix("whsec_")?).ok()?;
    (24..=64).contains(&key.len()).then_some(key)
}
fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let o = ip.octets();
            !(o[0] == 0
                || o[0] == 10
                || o[0] == 127
                || o[0] >= 224
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 169 && o[1] == 254)
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && (o[1] == 168 || o[1] == 0 || (o[1] == 88 && o[2] == 99)))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19 || (o[1] == 51 && o[2] == 100)))
                || (o[0] == 203 && o[1] == 0 && o[2] == 113))
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s = ip.segments();
            (s[0] & 0xe000) == 0x2000
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
                && s[0] != 0x2002
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
}
fn callback_url(raw: &str) -> Result<Url, ()> {
    let url = Url::parse(raw).map_err(|_| ())?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return Err(());
    }
    Ok(url)
}

fn matches_callback_host(url: &Url, host: &str) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port_or_known_default() == Some(443)
}

fn public_callback_addresses(
    addresses: impl Iterator<Item = SocketAddr>,
) -> Result<Vec<SocketAddr>, &'static str> {
    let addresses: Vec<_> = addresses.collect();
    if addresses.is_empty() {
        return Err("transient");
    }
    if addresses.iter().any(|addr| !public_ip(addr.ip())) {
        return Err("invalid_url");
    }
    Ok(addresses)
}

fn constant_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}
impl Events {
    pub fn from_env() -> io::Result<Self> {
        let account = env::var("SESSION_SCHEDULER_ACCOUNT").map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "SESSION_SCHEDULER_ACCOUNT required",
            )
        })?;
        if account.is_empty() || account.len() > 256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid account",
            ));
        }
        let dir = PathBuf::from(env::var("SESSION_SCHEDULER_STATE_DIR").map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "SESSION_SCHEDULER_STATE_DIR required",
            )
        })?);
        let state = StateFiles::open(dir)?;
        let subscriptions: Vec<Subscription> = match state.read(StateFile::Subscriptions)? {
            Some(file) => serde_json::from_reader(file).map_err(io::Error::other)?,
            None => Vec::new(),
        };
        if subscriptions.iter().any(|s| s.account != account) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "state belongs to another account",
            ));
        }
        #[cfg(windows)]
        let (subscriptions, rewrite) = {
            let mut subscriptions = subscriptions;
            let rewrite = subscription_secrets::decrypt(&mut subscriptions)?;
            (subscriptions, rewrite)
        };
        #[cfg(not(windows))]
        let rewrite = false;
        let pending = match state.read(StateFile::PendingEvents)? {
            Some(file) => serde_json::from_reader(file).map_err(io::Error::other)?,
            None => Vec::new(),
        };
        let revoked_grants = match state.read(StateFile::RevokedGrants)? {
            Some(file) => serde_json::from_reader(file).map_err(io::Error::other)?,
            None => RevokedGrants::new(),
        };
        let callback = env::var("SESSION_SCHEDULER_CALLBACK_URL").ok();
        let ip = env::var("SESSION_SCHEDULER_CALLBACK_IP")
            .ok()
            .map(|s| s.parse())
            .transpose()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid callback IP"))?;
        let loopback = env::var("SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK").as_deref() == Ok("1");
        let callback_host = match env::var("SESSION_SCHEDULER_CALLBACK_HOST") {
            Ok(host)
                if matches!(url::Host::parse(&host), Ok(url::Host::Domain(domain)) if domain == host)
                    && callback.is_none()
                    && ip.is_none()
                    && !loopback =>
            {
                Some(host)
            }
            Err(env::VarError::NotPresent) => None,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "callback host must be a domain and cannot be combined with a fixed callback",
                ));
            }
        };
        let service = Self {
            account,
            state,
            callback,
            callback_host,
            ip,
            loopback,
            last_delivery: Mutex::new(None),
            delivery_port: env::var("SESSION_SCHEDULER_DELIVERY_PORT")
                .ok()
                .map(|s| s.parse::<u16>().map_err(io::Error::other))
                .transpose()?,
            subscriptions: Mutex::new(subscriptions),
            revoked_grants: Mutex::new(revoked_grants),
            delivery: Mutex::new(()),
            pending: Mutex::new(PendingEvents {
                entries: pending,
                publish_after_sync: Vec::new(),
            }),
        };
        if let Some(url) = &service.callback {
            service.target(url).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid callback configuration",
                )
            })?;
        }
        service.cleanup_subscriptions(rewrite)?;
        Ok(service)
    }
    fn target(&self, raw: &str) -> Result<(Url, Option<IpAddr>), ()> {
        let url = callback_url(raw)?;
        if let Some(host) = &self.callback_host {
            return matches_callback_host(&url, host)
                .then_some((url, None))
                .ok_or(());
        }
        if self.callback.as_deref() != Some(raw) {
            return Err(());
        }
        if self.loopback
            && url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
        {
            return Ok((url, Some(IpAddr::V4(Ipv4Addr::LOCALHOST))));
        }
        let ip = self.ip.ok_or(())?;
        if url.scheme() != "https"
            || !matches!(url.host(), Some(url::Host::Domain(_)))
            || !public_ip(ip)
        {
            return Err(());
        }
        Ok((url, Some(ip)))
    }
    fn persist(&self, subs: &[Subscription]) -> io::Result<()> {
        #[cfg(windows)]
        let protected = {
            let mut protected = subs.to_vec();
            subscription_secrets::encrypt(&mut protected)?;
            protected
        };
        #[cfg(windows)]
        let subs = &protected;
        self.state.replace(StateFile::Subscriptions, |file| {
            serde_json::to_writer(file, subs).map_err(io::Error::other)
        })
    }
    pub fn revoke_grant(&self, grant: &str) -> io::Result<()> {
        // Wait for a callback already in flight before acknowledging revocation.
        let _delivery = self.delivery.lock().unwrap();
        let mut subscriptions = self.subscriptions.lock().unwrap();
        let mut revoked = self.revoked_grants.lock().unwrap();
        // Record the revocation before changing either file so restart can finish the purge.
        if !revoked.contains_key(grant) {
            let mut next = revoked.clone();
            // Keep the subscription IDs so old queue entries without a grant can be removed.
            let ids = subscriptions
                .iter()
                .filter(|sub| sub.grant.as_deref() == Some(grant))
                .map(|sub| sub.id.clone())
                .collect();
            next.insert(grant.to_owned(), ids);
            self.state.replace(StateFile::RevokedGrants, |file| {
                serde_json::to_writer(file, &next).map_err(io::Error::other)
            })?;
            *revoked = next;
        }
        self.purge_revocations(&mut subscriptions, &revoked)
    }

    pub fn resume_revocations(&self) -> io::Result<()> {
        let mut subscriptions = self.subscriptions.lock().unwrap();
        let revoked = self.revoked_grants.lock().unwrap();
        self.purge_revocations(&mut subscriptions, &revoked)
    }

    fn purge_revocations(
        &self,
        subscriptions: &mut Vec<Subscription>,
        revoked: &RevokedGrants,
    ) -> io::Result<()> {
        if revoked.is_empty() {
            return Ok(());
        }
        let mut pending = self.pending.lock().unwrap();
        self.sync_pending(&mut pending)?;
        let mut next = pending.entries.clone();
        next.retain(|event| {
            !event.grant.as_ref().is_some_and(|grant| revoked.contains_key(grant))
                && !revoked.values().any(|ids| ids.contains(&event.subscription_id))
        });
        if next.len() != pending.entries.len() {
            self.persist_pending(&next)?;
            pending.entries = next;
        }
        let mut next = subscriptions.clone();
        next.retain(|sub| !sub.grant.as_ref().is_some_and(|grant| revoked.contains_key(grant)));
        if next.len() != subscriptions.len() {
            self.persist(&next)?;
            *subscriptions = next;
        }
        Ok(())
    }

    pub(crate) fn is_revoked(&self, grant: Option<&str>) -> bool {
        grant.is_some_and(|grant| self.revoked_grants.lock().unwrap().contains_key(grant))
    }

    pub fn cleanup(&self) -> io::Result<()> {
        self.cleanup_subscriptions(false)
    }

    fn cleanup_subscriptions(&self, rewrite: bool) -> io::Result<()> {
        let mut lock = self
            .subscriptions
            .lock()
            .map_err(|_| io::Error::other("subscription lock poisoned"))?;
        let now = Utc::now();
        let mut next = lock.clone();
        if crate::access::managed() && crate::access::policy()["revoked"] == true {
            next.clear();
        }
        next.retain(|s| s.expires > now);
        for sub in &mut next {
            if sub.old_secret_until.is_none_or(|until| until <= now) {
                sub.old_secret = None;
                sub.old_secret_until = None;
            }
        }
        if rewrite || *lock != next {
            self.persist(&next)?;
            *lock = next;
        }
        Ok(())
    }
    fn id(&self, url: &str, event: TurnEvent, args: &str) -> String {
        let mut h = Sha256::new();
        for part in [&self.account[..], url, event.name(), args] {
            h.update((part.len() as u64).to_be_bytes());
            h.update(part.as_bytes());
        }
        format!("sub_{:x}", h.finalize())
    }
    fn send(&self, sub: &Subscription, id: &str, body: &Value) -> Result<Value, &'static str> {
        let (url, ip) = self.target(&sub.url).map_err(|_| "invalid_url")?;
        let host = url.host_str().ok_or("invalid_url")?;
        let port = url.port_or_known_default().ok_or("invalid_url")?;
        let addresses = match ip {
            Some(ip) => vec![SocketAddr::new(ip, port)],
            None => {
                public_callback_addresses((host, port).to_socket_addrs().map_err(|_| "transient")?)?
            }
        };
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|_| "invalid_url")?;
        let body = serde_json::to_vec(body).map_err(|_| "challenge_failed")?;
        if body.len() > 262144 {
            return Err("challenge_failed");
        }
        let ts = Utc::now().timestamp().to_string();
        let sign = |secret: &str| -> Option<String> {
            let key = secret_key(secret)?;
            let mut mac = HmacSha256::new_from_slice(&key).ok()?;
            mac.update(format!("{id}.{ts}.").as_bytes());
            mac.update(&body);
            Some(format!(
                "v1,{}",
                STANDARD.encode(mac.finalize().into_bytes())
            ))
        };
        let mut signature = sign(&sub.secret).ok_or("challenge_failed")?;
        if sub.old_secret_until.is_some_and(|until| until > Utc::now()) {
            if let Some(old) = sub.old_secret.as_deref().and_then(sign) {
                signature.push(' ');
                signature.push_str(&old);
            }
        }
        let mut response = client
            .post(url)
            .header("Content-Type", "application/json")
            .header("webhook-id", id)
            .header("webhook-timestamp", ts)
            .header("webhook-signature", signature)
            .header("X-MCP-Subscription-Id", &sub.id)
            .body(body)
            .send()
            .map_err(|e| {
                if e.is_timeout() {
                    "timeout"
                } else {
                    "transient"
                }
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(if matches!(status.as_u16(), 410 | 413) {
                "permanent"
            } else if status.is_server_error() || matches!(status.as_u16(), 408 | 429) {
                "transient"
            } else {
                "challenge_failed"
            });
        }
        let mut bytes = Vec::new();
        response
            .by_ref()
            .take(8193)
            .read_to_end(&mut bytes)
            .map_err(|_| "challenge_failed")?;
        if bytes.len() > 8192 {
            return Err("challenge_failed");
        }
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
    // Dot must echo an event ID observed on this grant. A callback HTTP status
    // alone never advances the confirmation displayed in the local reader.
    pub fn confirm(&self, args: &Value, grant: Option<&str>) -> bool {
        let (Some(session), Some(event)) = (args["session_id"].as_str(), args["event_id"].as_str())
        else {
            return false;
        };
        if !crate::access::managed()
            || !crate::access::active()
            || (self.delivery_port.is_some() && grant.is_none())
        {
            return false;
        }
        let mut lock = self.subscriptions.lock().unwrap();
        if self.is_revoked(grant) {
            return false;
        }
        let mut next = lock.clone();
        let now = Utc::now();
        let Some((sub, index)) = next.iter_mut().find_map(|sub| {
            if sub.grant.as_deref() != grant || sub.expires <= now {
                return None;
            }
            let index = sub
                .accepted
                .iter()
                .position(|accepted| accepted.matches(session, event))?;
            Some((sub, index))
        }) else {
            return false;
        };
        let accepted = sub.accepted.remove(index);
        sub.accepted.retain(|accepted| !accepted.matches(session, event));
        if let AcceptedEvent::Completion(receipt) = accepted {
            sub.receipt = Some((now, receipt));
        }
        sub.confirmed = Some((now, event.to_owned()));
        if self.persist(&next).is_err() {
            return false;
        }
        *lock = next;
        true
    }
    pub fn confirmations(&self) -> (Option<String>, Option<Receipt>) {
        let subscriptions = self.subscriptions.lock().unwrap();
        let confirmed = subscriptions
            .iter()
            .filter_map(|s| s.confirmed.as_ref())
            .max_by_key(|(time, _)| *time)
            .map(|(_, id)| id.clone());
        let receipt = subscriptions
            .iter()
            .filter_map(|s| s.receipt.as_ref())
            .max_by_key(|(time, _)| *time)
            .map(|(_, receipt)| receipt.clone());
        (confirmed, receipt)
    }

    pub fn dispatch(&self, method: &str, params: &Value) -> Option<Result<Value, Value>> {
        match method {
            "events/list" => Some(Ok(json!({"events":[
                TurnEvent::Completed.catalog_entry("A delegated turn reached a confirmed terminal outcome."),
                TurnEvent::RecoveryRequired.catalog_entry("A delegated turn still has an unknown outcome after automatic recovery."),
                TurnEvent::QuestionAsked.catalog_entry("An agent requested user input."),
                TurnEvent::QuestionResolved.catalog_entry("An agent question was resolved."),
                TurnEvent::QueuePaused.catalog_entry("The session queue paused. Inspect queue_pause before resuming."),
                TurnEvent::ApprovalRequested.catalog_entry("A tool needs approval. Fetch details with list_approvals."),
            ]}))),
            "events/subscribe" | "events/unsubscribe" => Some(self.change(method, params)),
            _ => None,
        }
    }
    fn change(&self, method: &str, p: &Value) -> Result<Value, Value> {
        let event = match p.get("name").and_then(Value::as_str) {
            Some("queue.paused") => TurnEvent::QueuePaused,
            Some("turn.completed") => TurnEvent::Completed,
            Some("turn.recovery_required") => TurnEvent::RecoveryRequired,
            Some("question.asked") => TurnEvent::QuestionAsked,
            Some("question.resolved") => TurnEvent::QuestionResolved,
            Some("approval.requested") => TurnEvent::ApprovalRequested,
            _ => return Err(invalid()),
        };
        let args = p["arguments"].as_object().ok_or_else(invalid)?;
        let session_id = match args.len() {
            0 => None,
            1 => Some(
                args.get("session_id")
                    .and_then(Value::as_str)
                    .filter(|id| valid_id(id) && (method == "events/unsubscribe" || crate::access::active()))
                    .ok_or_else(invalid)?
                    .to_owned(),
            ),
            _ => return Err(invalid()),
        };
        let canonical = p["arguments"].to_string();
        if p.pointer("/delivery/mode").and_then(Value::as_str) != Some("webhook") {
            return Err(invalid());
        }
        let url = p
            .pointer("/delivery/url")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        self.target(url)
            .map_err(|_| callback_error("invalid_url"))?;
        self.cleanup()
            .map_err(|_| json!({"code":-32603,"message":"Internal error"}))?;
        let grant = if self.delivery_port.is_some() {
            Some(
                p["_schedulerGrant"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 128)
                    .ok_or_else(invalid)?
                    .to_owned(),
            )
        } else {
            None
        };
        // A new authorization must never inherit an older grant's pending events.
        let id = match &grant {
            Some(key) => self.id(&format!("{url}#{key}"), event, &canonical),
            None => self.id(url, event, &canonical),
        };
        if method == "events/unsubscribe" {
            let mut lock = self.subscriptions.lock().map_err(|_| invalid())?;
            let mut next = lock.clone();
            next.retain(|s| s.id != id);
            self.persist(&next)
                .map_err(|_| json!({"code":-32603,"message":"Internal error"}))?;
            *lock = next;
            return Ok(json!({}));
        }
        let secret = p
            .pointer("/delivery/secret")
            .and_then(Value::as_str)
            .filter(|s| secret_key(s).is_some())
            .ok_or_else(invalid)?;
        if p.get("cursor").is_some_and(|v| !v.is_null()) {
            return Err(invalid());
        }
        let ttl = match p.get("ttlMs") {
            None | Some(Value::Null) => MAX_TTL_MS,
            Some(v) => v
                .as_i64()
                .filter(|x| *x > 0)
                .ok_or_else(invalid)?
                .min(MAX_TTL_MS),
        };
        let expires = Utc::now() + ChronoDuration::milliseconds(ttl);
        let mut sub = Subscription {
            event,
            id: id.clone(),
            account: self.account.clone(),
            url: url.to_owned(),
            secret: secret.to_owned(),
            expires,
            old_secret: None,
            old_secret_until: None,
            verified_at: None,
            grant,
            session_id,
            delivered_questions: HashSet::new(),
            accepted: vec![],
            confirmed: None,
            receipt: None,
        };
        let mut lock = self.subscriptions.lock().map_err(|_| invalid())?;
        if self.is_revoked(sub.grant.as_deref()) {
            return Err(json!({"code":-32001,"message":"Access revoked"}));
        }
        let cached = lock
            .iter()
            .find(|s| {
                s.id == id
                    && s.account == self.account
                    && s.url == url
                    && s.secret == secret
                    && s.expires > Utc::now()
                    && s.verified_at.is_some_and(|at| {
                        at <= Utc::now()
                            && at + ChronoDuration::seconds(VERIFICATION_SECONDS) > Utc::now()
                    })
            })
            .and_then(|s| s.verified_at);
        if cached.is_none() {
            let challenge = Uuid::new_v4().to_string();
            let response = self
                .send(
                    &sub,
                    &format!("msg_{}", Uuid::new_v4()),
                    &json!({"type":"verification","challenge":challenge}),
                )
                .map_err(|reason| {
                    callback_error(if reason == "transient" || reason == "permanent" {
                        "challenge_failed"
                    } else {
                        reason
                    })
                })?;
            if !response
                .get("challenge")
                .and_then(Value::as_str)
                .is_some_and(|s| constant_eq(s, &challenge))
            {
                return Err(callback_error("challenge_failed"));
            }
            sub.verified_at = Some(Utc::now());
        } else {
            sub.verified_at = cached;
        }
        let expires = Utc::now() + ChronoDuration::milliseconds(ttl);
        sub.expires = expires;
        let mut next = lock.clone();
        if let Some(old) = next.iter().find(|s| s.id == id && s.expires > Utc::now()) {
            sub.delivered_questions = old.delivered_questions.clone();
            sub.accepted = old.accepted.clone();
            sub.confirmed = old.confirmed.clone();
            sub.receipt = old.receipt.clone();
            if old.secret != sub.secret {
                sub.old_secret = Some(old.secret.clone());
                sub.old_secret_until = Some(Utc::now() + ChronoDuration::seconds(ROTATION_SECONDS));
            } else {
                sub.old_secret = old.old_secret.clone();
                sub.old_secret_until = old.old_secret_until;
            }
        }
        next.retain(|s| s.id != id && s.expires > Utc::now());
        next.push(sub);
        self.persist(&next)
            .map_err(|_| json!({"code":-32603,"message":"Internal error"}))?;
        *lock = next;
        Ok(
            json!({"id":id,"refreshBefore":expires.to_rfc3339_opts(chrono::SecondsFormat::AutoSi,true),"cursor":null,"truncated":false}),
        )
    }
    pub fn persisted_completions(&self) -> Vec<(String, String, String)> {
        self.pending
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|event| event.event == TurnEvent::Completed)
            .map(|event| {
                (
                    event.session_id.clone(),
                    event.turn_id.clone(),
                    event.reason.clone(),
                )
            })
            .collect()
    }

    pub fn queue_turn_event(
        &self,
        event: TurnEvent,
        session_id: &str,
        turn_id: &str,
        reason: &str,
        pause: Option<&str>,
        publish: impl FnOnce() + Send + 'static,
    ) -> io::Result<()> {
        if !valid_id(session_id)
            || !valid_id(turn_id)
            || !matches!(
                (event, reason),
                (
                    TurnEvent::Completed,
                    "end_turn"
                        | "refusal"
                        | "max_tokens"
                        | "max_turn_requests"
                        | "failed"
                        | "cancelled"
                ) | (TurnEvent::RecoveryRequired, "outcome_unknown")
            )
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid turn event",
            ));
        }

        self.enqueue(event, session_id, turn_id, reason, None, pause, publish)
    }

    pub fn queue_approval(&self, session: &str, turn: &str, request: &str) -> io::Result<()> {
        self.enqueue(TurnEvent::ApprovalRequested, session, turn, "", Some(request), None, || {})
    }

    pub fn queue_question(
        &self,
        session: &str,
        turn: &str,
        request: &str,
        resolved: bool,
    ) -> io::Result<()> {
        if ![session, turn, request].into_iter().all(valid_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid question event",
            ));
        }
        let event = if resolved {
            TurnEvent::QuestionResolved
        } else {
            TurnEvent::QuestionAsked
        };
        self.enqueue(event, session, turn, "", Some(request), None, || {})
    }

    fn enqueue(
        &self,
        event: TurnEvent,
        session_id: &str,
        turn_id: &str,
        reason: &str,
        request: Option<&str>,
        pause: Option<&str>,
        publish: impl FnOnce() + Send + 'static,
    ) -> io::Result<()> {
        if crate::access::policy()["revoked"] == true {
            publish();
            return Ok(());
        }
        let subscriptions = self
            .subscriptions
            .lock()
            .map_err(|_| io::Error::other("subscription lock poisoned"))?;
        let now = Utc::now();
        let events = subscriptions
            .iter()
            .filter(|sub| {
                (sub.event == event || (pause.is_some() && sub.event == TurnEvent::QueuePaused))
                    && sub.expires > now
                    && !self.is_revoked(sub.grant.as_deref())
                    && sub.session_id.as_deref().is_none_or(|id| id == session_id)
            })
            .filter_map(|sub| {
                // Persist both notices before publishing the turn. A recovered turn
                // can pause again for a different reason under the same subscription.
                let identity = if sub.event == TurnEvent::QueuePaused {
                    json!([sub.id, session_id, turn_id, pause])
                } else {
                    json!([sub.id, session_id, turn_id, request])
                };
                let event_id = format!(
                    "evt_{:x}",
                    Sha256::digest(identity.to_string())
                );
                if sub.delivered_questions.contains(&event_id) {
                    return None;
                }
                Some(PendingEvent {
                    first_pass: Arc::new(AtomicBool::new(true)),
                    event: sub.event,
                    subscription_id: sub.id.clone(),
                    grant: sub.grant.clone(),
                    event_id,
                    request_id: request.map(str::to_owned),
                    timestamp: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    session_id: session_id.to_owned(),
                    turn_id: turn_id.to_owned(),
                    reason: if sub.event == TurnEvent::QueuePaused { pause? } else { reason }.to_owned(),
                })
            })
            .collect::<Vec<_>>();
        if events.is_empty() {
            drop(subscriptions);
            publish();
            return Ok(());
        }

        let mut pending = self
            .pending
            .lock()
            .map_err(|_| io::Error::other("pending events lock poisoned"))?;
        for entry in events {
            if !pending
                .entries
                .iter()
                .any(|other| other.event_id == entry.event_id)
            {
                pending.entries.push(entry);
            }
        }
        drop(subscriptions);
        pending.publish_after_sync.push(Box::new(publish));
        self.sync_pending(&mut pending)
    }

    fn sync_pending(&self, pending: &mut PendingEvents) -> io::Result<()> {
        if !pending.publish_after_sync.is_empty() {
            self.persist_pending(&pending.entries)?;
            // Publish before the delivery worker can take a snapshot of these events.
            for publish in pending.publish_after_sync.drain(..) {
                publish();
            }
        }
        Ok(())
    }

    fn persist_pending(&self, pending: &[PendingEvent]) -> io::Result<()> {
        self.state.replace(StateFile::PendingEvents, |file| {
            serde_json::to_writer(file, pending).map_err(io::Error::other)
        })
    }

    fn permits_delivery(&self, sub: &Subscription) -> bool {
        let (port, grant) = match (self.delivery_port, &sub.grant) {
            (None, None) => return true,
            (Some(port), Some(grant)) => (port, grant),
            _ => return false,
        };
        // A local process that takes over the supervisor port cannot approve a delivery.
        let body = json!({"grant":grant,"nonce":Uuid::new_v4().to_string()}).to_string();
        let check = || -> Option<bool> {
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(6))
                .build()
                .ok()?;
            let response = client
                .post(format!("http://127.0.0.1:{port}/permit"))
                .body(body.clone())
                .send()
                .ok()?;
            if response.status() != 200 {
                return None;
            }
            let mut proof = String::new();
            response.take(65).read_to_string(&mut proof).ok()?;
            let token = env::var("SESSION_SCHEDULER_BEARER_TOKEN").ok()?;
            let mut mac = HmacSha256::new_from_slice(token.as_bytes()).ok()?;
            mac.update(body.as_bytes());
            Some(constant_eq(
                &proof,
                &format!("{:x}", mac.finalize().into_bytes()),
            ))
        };
        check().unwrap_or(false)
    }

    pub fn include_pending_notices(&self, turns: &mut HashSet<String>) {
        let pending = self.pending.lock().unwrap();
        turns.extend(pending.entries.iter().filter(|entry| entry.first_pass.load(Ordering::Relaxed)
            && matches!(entry.event, TurnEvent::Completed | TurnEvent::RecoveryRequired))
            .map(|entry| entry.turn_id.clone()));
    }

    // Only the delivery worker calls this. Queue writes can proceed while it sends.
    pub fn deliver_pending(&self) -> io::Result<()> {
        let batch = {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| io::Error::other("pending events lock poisoned"))?;
            self.sync_pending(&mut pending)?;
            pending.entries.clone()
        };
        let mut finished = HashSet::new();
        let mut failure = None;
        for event in batch {
            let outcome = self.deliver_one(&event);
            // A failed receipt write must not hold quit or starve later notices.
            // The batch snapshot shares this process-local flag with the outbox.
            event.first_pass.store(false, Ordering::Relaxed);
            match outcome {
                Ok(true) => { finished.insert(event.event_id); }
                Ok(false) => {}
                Err(error) => failure = Some(error),
            }
        }
        if !finished.is_empty() {
            let mut pending = self.pending.lock().unwrap();
            self.sync_pending(&mut pending)?;
            let mut next = pending.entries.clone();
            next.retain(|event| !finished.contains(&event.event_id));
            self.persist_pending(&next)?;
            pending.entries = next;
        }
        failure.map_or(Ok(()), Err)
    }

    // True when this entry can be removed from the durable retry queue.
    fn deliver_one(&self, event: &PendingEvent) -> io::Result<bool> {
        let current = self
            .subscriptions
            .lock()
            .map_err(|_| io::Error::other("subscription lock poisoned"))?
            .iter()
            .find(|sub| sub.id == event.subscription_id && sub.expires > Utc::now())
            .cloned();
        if let Some(sub) = current {
            if sub.delivered_questions.contains(&event.event_id) {
                return Ok(true);
            }
            let policy = crate::access::policy();
            if policy.is_null() { return Ok(false); }
            if policy["revoked"] == true {
                return Ok(true);
            }
            if !self.permits_delivery(&sub) {
                *self.last_delivery.lock().unwrap() = Some("authorization_required");
                return Ok(false);
            }
            // A permit can arrive after a revocation, unsubscribe, renewal or key rotation.
            let _delivery = sub.grant.as_ref().map(|_| self.delivery.lock().unwrap());
            if self.is_revoked(sub.grant.as_deref()) {
                return Ok(false);
            }
            if sub.grant.is_some()
                && !self
                    .subscriptions
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|current| current == &sub && current.expires > Utc::now())
            {
                return Ok(false);
            }
            if sub.event != event.event
                || sub
                    .session_id
                    .as_ref()
                    .is_some_and(|id| *id != event.session_id)
            {
                *self.last_delivery.lock().unwrap() = Some("authorization_required");
                return Ok(true);
            }
            if !crate::access::active() { return Ok(false); }
            let result = self.send(&sub, &event.event_id, &event.body());
            *self.last_delivery.lock().unwrap() = Some(match &result {
                Ok(_) => "callback_accepted",
                Err("transient" | "timeout") => "retrying",
                Err(_) => "failed",
            });
            if result.is_ok() && (event.request_id.is_some() || crate::access::managed()) {
                // Persist before deleting the pending copy so a restart can reconcile both.
                let mut lock = self
                    .subscriptions
                    .lock()
                    .map_err(|_| io::Error::other("subscription lock poisoned"))?;
                let mut next = lock.clone();
                if let Some(current) = next.iter_mut().find(|s| s.id == sub.id) {
                    if event.request_id.is_some() {
                        current.delivered_questions.insert(event.event_id.clone());
                    }
                    if crate::access::managed() {
                        let accepted = if event.event == TurnEvent::Completed {
                            AcceptedEvent::Completion(Receipt {
                                session_id: event.session_id.clone(),
                                turn_id: event.turn_id.clone(),
                                event_id: event.event_id.clone(),
                            })
                        } else {
                            AcceptedEvent::Legacy(
                                event.session_id.clone(),
                                event.event_id.clone(),
                            )
                        };
                        let already_accepted = current.accepted.iter().any(|entry| {
                            entry.matches(&event.session_id, &event.event_id)
                        });
                        let already_confirmed = current.confirmed.as_ref()
                            .is_some_and(|(_, id)| *id == event.event_id);
                        if !already_accepted && !already_confirmed {
                            current.accepted.push(accepted);
                        }
                        if current.accepted.len() > 32 {
                            current.accepted.remove(0);
                        }
                    }
                    self.persist(&next)?;
                    *lock = next;
                }
            }
            if matches!(result, Err("transient" | "timeout")) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_question_does_not_hold_completed_turn_at_quit() {
        use std::{process::Command, thread};
        use tiny_http::{Response, Server};
        if env::var_os("QUIT_CALLBACK_CHILD").is_none() {
            let dir = env::temp_dir().join(Uuid::new_v4().to_string());
            let status = Command::new(env::current_exe().unwrap())
                .args(["--exact", "events::tests::slow_question_does_not_hold_completed_turn_at_quit"])
                .env_clear()
                .env("QUIT_CALLBACK_CHILD", "1")
                .env("SESSION_SCHEDULER_STATE_DIR", &dir)
                .env("SESSION_SCHEDULER_ACCOUNT", "test")
                .env("SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK", "1")
                .status().unwrap();
            let _ = std::fs::remove_dir_all(dir);
            assert!(status.success());
            return;
        }
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/callback", server.server_addr());
        env::set_var("SESSION_SCHEDULER_CALLBACK_URL", &url);
        let events = Events::from_env().unwrap();
        let receive = || {
            let mut request = server.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
            let body: Value = serde_json::from_reader(request.as_reader()).unwrap();
            (request, body)
        };
        thread::scope(|scope| {
            for name in ["turn.completed", "question.asked"] {
                let params = json!({"name":name,"arguments":{},
                    "delivery":{"mode":"webhook","url":url,"secret":format!("whsec_{}",STANDARD.encode([7;32]))}});
                let service = &events;
                let subscription = scope.spawn(move || service.dispatch("events/subscribe", &params).unwrap().unwrap());
                let (request, body) = receive();
                request.respond(Response::from_string(json!({"challenge":body["challenge"]}).to_string())).unwrap();
                subscription.join().unwrap();
            }
            events.queue_turn_event(TurnEvent::Completed, "one", "done", "end_turn", None, || {}).unwrap();
            events.queue_question("two", "other", "request", false).unwrap();
            let remaining = || {
                let mut turns = HashSet::new();
                events.include_pending_notices(&mut turns);
                turns
            };
            assert_eq!(remaining(), HashSet::from(["done".to_owned()]));
            scope.spawn(|| events.deliver_pending().unwrap());
            let (completion, body) = receive();
            assert_eq!(body["name"], "turn.completed");
            completion.respond(Response::empty(200)).unwrap();
            let (question, body) = receive();
            assert_eq!(body["name"], "question.asked");
            assert!(remaining().is_empty());
            question.respond(Response::empty(200)).unwrap();
        });
    }

    #[test]
    fn question_webhooks_survive_restart_and_respect_session_filters() {
        use std::{process::Command, sync::mpsc, thread};
        use tiny_http::{Response, Server};
        if env::var_os("QUESTION_WEBHOOK_CHILD").is_none() {
            let dir = env::temp_dir().join(Uuid::new_v4().to_string());
            let status = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "events::tests::question_webhooks_survive_restart_and_respect_session_filters",
                ])
                .env_clear()
                .env("QUESTION_WEBHOOK_CHILD", "1")
                .env("SESSION_SCHEDULER_STATE_DIR", &dir)
                .env("SESSION_SCHEDULER_ACCOUNT", "test")
                .env("SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK", "1")
                .status()
                .unwrap();
            let _ = std::fs::remove_dir_all(dir);
            assert!(status.success());
            return;
        }
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/callback", server.server_addr());
        env::set_var("SESSION_SCHEDULER_CALLBACK_URL", &url);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let body: Value = serde_json::from_reader(request.as_reader()).unwrap();
                if body["type"] != "verification" {
                    tx.send(body.clone()).unwrap();
                }
                request
                    .respond(Response::from_string(
                        json!({"challenge":body["challenge"]}).to_string(),
                    ))
                    .unwrap();
            }
        });
        let events = Events::from_env().unwrap();
        let subscribe = |name: &str, session: &str| {
            let params = json!({
                "name":name,"arguments":{"session_id":session},
                "delivery":{"mode":"webhook","url":url,"secret":format!("whsec_{}",STANDARD.encode([7;32]))}
            });
            events.dispatch("events/subscribe", &params).unwrap()
        };
        assert!(subscribe("question.asked", "").is_err());
        assert_ne!(
            subscribe("question.asked", "one").unwrap()["id"],
            subscribe("question.asked", "two").unwrap()["id"]
        );
        subscribe("question.resolved", "one").unwrap();
        events
            .queue_question("one", "turn", "request", false)
            .unwrap();
        drop(events);
        let events = Events::from_env().unwrap();
        events
            .queue_question("one", "turn", "request", false)
            .unwrap();
        events
            .queue_question("one", "turn", "request", true)
            .unwrap();
        events
            .queue_question("other", "turn", "request", true)
            .unwrap();
        events.deliver_pending().unwrap();
        let asked = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let resolved = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(asked["name"], "question.asked");
        assert_eq!(resolved["name"], "question.resolved");
        assert_ne!(asked["eventId"], resolved["eventId"]);
        assert_eq!(
            asked["data"],
            json!({"session_id":"one","turn_id":"turn","request_id":"request"})
        );
        assert_eq!(resolved["data"], asked["data"]);
        drop(events);
        let events = Events::from_env().unwrap();
        events
            .queue_question("one", "turn", "request", true)
            .unwrap();
        events.deliver_pending().unwrap();
        assert!(rx.try_recv().is_err());

        let workspace = PathBuf::from(env::var_os("SESSION_SCHEDULER_STATE_DIR").unwrap())
            .canonicalize()
            .unwrap();
        let policy = workspace.join("environment.json");
        env::set_var("SESSION_SCHEDULER_ENVIRONMENT_FILE", &policy);
        std::fs::write(&policy, json!({"runtimeModeCeiling":"read-only"}).to_string()).unwrap();
        events
            .queue_question("one", "turn", "in_scope", false)
            .unwrap();
        events.deliver_pending().unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap()["data"]["request_id"],
            "in_scope"
        );
        events
            .queue_question("one", "turn", "pending", false)
            .unwrap();
        std::fs::write(
            &policy,
            json!({"revoked":true}).to_string(),
        )
        .unwrap();
        events.deliver_pending().unwrap();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn trusted_callback_host_allows_subscription_paths_on_https() {
        let host = "receiver.example.com";
        for raw in [
            "https://receiver.example.com/events/first",
            "https://receiver.example.com:443/events/second?delivery=webhook",
        ] {
            let url = callback_url(raw).unwrap();
            assert!(matches_callback_host(&url, host), "{raw}");
        }

        for raw in [
            "http://receiver.example.com/events",
            "https://receiver.example.com:8443/events",
            "https://nested.receiver.example.com/events",
            "https://receiver.example.com.example.org/events",
            "https://receiver.example.com./events",
            "https://user:password@receiver.example.com/events",
            "https://receiver.example.com/events#fragment",
            "https://127.0.0.1/events",
        ] {
            assert!(
                !callback_url(raw).is_ok_and(|url| matches_callback_host(&url, host)),
                "{raw}"
            );
        }
    }

    #[test]
    fn callback_dns_rejects_mixed_public_and_nonpublic_answers() {
        let v4 = "8.8.8.8:443".parse().unwrap();
        let v6 = "[2606:4700:4700::1111]:443".parse().unwrap();
        assert_eq!(
            public_callback_addresses([v4, v6].into_iter()),
            Ok(vec![v4, v6])
        );
        assert_eq!(
            public_callback_addresses(std::iter::empty()),
            Err("transient")
        );
        for raw in [
            "127.0.0.1:443",
            "192.168.0.1:443",
            "169.254.169.254:443",
            "100.64.0.1:443",
            "[::1]:443",
            "[::ffff:10.0.0.1]:443",
            "[fd00::1]:443",
            "[2001:db8::1]:443",
        ] {
            let nonpublic = raw.parse().unwrap();
            assert_eq!(
                public_callback_addresses([v4, nonpublic].into_iter()),
                Err("invalid_url"),
                "{raw}"
            );
        }
    }
}
