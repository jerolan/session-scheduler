use crate::{acp::known_stop_reason, state_files::StateFiles};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, io,
    ops::Deref,
    sync::{Arc, Mutex, MutexGuard},
};

type SessionRecords = BTreeMap<String, Value>;
pub(crate) type Sessions = Arc<SessionRegistry>;
struct Registry {
    rows: SessionRecords,
    exiting: bool,
}
pub(crate) struct SessionRegistry {
    records: Mutex<Registry>,
    database: Option<Mutex<Connection>>,
    _state: Option<StateFiles>,
    queue_worker: std::sync::OnceLock<std::thread::Thread>,
}
pub(crate) struct SessionGuard<'a> {
    records: MutexGuard<'a, Registry>,
    database: &'a Option<Mutex<Connection>>,
    before: BTreeMap<String, Option<Value>>,
}
impl Deref for SessionGuard<'_> {
    type Target = SessionRecords;
    fn deref(&self) -> &Self::Target {
        &self.records.rows
    }
}
impl SessionGuard<'_> {
    // Overlay the global pause without erasing provider/recovery pauses. The same lock
    // protects both the shutdown boundary and the last check before reserving a turn.
    pub fn exiting(&self) -> bool { self.records.exiting }

    pub fn pause_for_exit(&mut self) -> rusqlite::Result<()> {
        if !self.exiting() {
            if let Some(db) = self.database {
                db.lock().unwrap().execute("INSERT OR IGNORE INTO app_pause VALUES ('app_exiting')", [])?;
            }
            self.records.exiting = true;
        }
        Ok(())
    }

    fn remember(&mut self, id: &str) {
        if self.database.is_some() && !self.before.contains_key(id) {
            self.before
                .insert(id.to_owned(), self.records.rows.get(id).map(registry_metadata));
        }
    }
    pub(crate) fn get_mut(&mut self, id: &str) -> Option<&mut Value> {
        self.remember(id);
        self.records.rows.get_mut(id)
    }
    pub(crate) fn insert(&mut self, id: String, mut record: Value) -> Option<Value> {
        self.remember(&id);
        if record.get("created_at").is_none_or(Value::is_null) {
            // Keep the first creation time when a caller replaces the record wholesale.
            record["created_at"] = self
                .records.rows
                .get(&id)
                .and_then(|old| old.get("created_at").cloned())
                .filter(|created| !created.is_null())
                .unwrap_or_else(|| json!(chrono::Utc::now().to_rfc3339()));
        }
        self.records.rows.insert(id, record)
    }
    pub(crate) fn remove(&mut self, id: &str) -> Option<Value> {
        self.remember(id);
        self.records.rows.remove(id)
    }
}
impl Drop for SessionGuard<'_> {
    fn drop(&mut self) {
        if self.before.is_empty() {
            return;
        }
        if let Some(database) = self.database {
            if let Err(error) =
                save_registry(&mut database.lock().unwrap(), &self.records.rows, &self.before)
            {
                // Never acknowledge or launch work after losing durable registry state.
                eprintln!("session registry unavailable: {error}");
                std::process::exit(1);
            }
        }
    }
}
pub(crate) enum Activity { Read, Subscription }

impl Activity {
    fn key(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Subscription => "subscription",
        }
    }
}

impl SessionRegistry {
    pub(crate) fn record_activity(&self, kind: Activity) {
        let Some(database) = &self.database else { return };
        let database = database.lock().unwrap();
        if let Err(error) = database.execute(
            "INSERT OR REPLACE INTO dot_activity (kind, at) VALUES (?, ?)",
            [kind.key(), &chrono::Utc::now().to_rfc3339()],
        ) {
            eprintln!("could not save Dot activity: {error}");
        }
    }

    pub(crate) fn last_activity(&self, kind: Activity) -> Option<String> {
        self.database.as_ref()?.lock().unwrap().query_row(
            "SELECT at FROM dot_activity WHERE kind = ?", [kind.key()], |row| row.get(0),
        ).ok()
    }

    pub(crate) fn wake_queue(&self) {
        if let Some(worker) = self.queue_worker.get() { worker.unpark(); }
    }
    pub(crate) fn watch_queue(&self) {
        self.queue_worker.set(std::thread::current()).unwrap();
    }
    pub(crate) fn lock(&self) -> Result<SessionGuard<'_>, ()> {
        self.records
            .lock()
            .map(|records| SessionGuard {
                records,
                database: &self.database,
                before: BTreeMap::new(),
            })
            .map_err(|_| ())
    }
    pub(crate) fn new(persistent: bool) -> io::Result<Self> {
        if !persistent {
            return Ok(Self {
                records: Mutex::new(Registry { rows: BTreeMap::new(), exiting: false }),
                database: None,
                queue_worker: Default::default(),
                _state: None,
            });
        }
        let directory = env::var_os("SESSION_SCHEDULER_STATE_DIR")
            .ok_or_else(|| io::Error::other("state directory required"))?;
        let mut state = StateFiles::open(directory.into())?;
        let database = Connection::open_with_flags(
            state.database_path()?,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(io::Error::other)?;
        database
            .execute_batch(
                "PRAGMA synchronous=FULL;
                 CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, metadata TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS app_pause (reason TEXT PRIMARY KEY);
                 CREATE TABLE IF NOT EXISTS dot_activity (kind TEXT PRIMARY KEY, at TEXT NOT NULL);",
            )
            .map_err(io::Error::other)?;
        if env::var("SESSION_SCHEDULER_DESKTOP_START").as_deref() == Ok("1") {
            database.execute("DELETE FROM app_pause WHERE reason='app_exiting'", []).map_err(io::Error::other)?;
        }
        let exiting = database.query_row("SELECT EXISTS(SELECT 1 FROM app_pause WHERE reason='app_exiting')", [], |r| r.get(0))
            .map_err(io::Error::other)?;
        let records = load_records(&database).map_err(io::Error::other)?;
        Ok(Self {
            records: Mutex::new(Registry { rows: records, exiting }),
            database: Some(Mutex::new(database)),
            queue_worker: Default::default(),
            _state: Some(state),
        })
    }
}

fn load_records(
    database: &Connection,
) -> Result<SessionRecords, Box<dyn std::error::Error + Send + Sync>> {
    let mut statement = database.prepare("SELECT id, metadata FROM sessions")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut records = BTreeMap::new();
    for row in rows {
        let (id, metadata) = row?;
        let mut record = registry_metadata(&serde_json::from_str(&metadata)?);
        let unresolved = record["unresolved_turn_ids"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty());
        let active = !matches!(
            record["status"].as_str(),
            Some("completed" | "failed" | "cancelled" | "idle")
        );
        if active {
            record["status"] = json!("pending_confirmation");
            if record["native_adapter"] == true && record["agent"] == "claude" {
                crate::claude::expire(&mut record);
            }
        }
        record["restart_blocked"] = json!(active || (unresolved && record["native_adapter"] != true));
        if record["native_adapter"] == true {
            if record["agent"] == "acp" {
                record["restart_blocked"] = json!(true);
                if !active && !crate::queue::waiting(&record).is_empty() && record["queue_pause"].is_null() {
                    record["queue_pause"] = json!("recovery_required");
                }
                record["capabilities"]["continue"] = json!(false);
                record["capabilities"]["change_model"] = json!(false);
            }
            // Older registries duplicated prompt text in each idempotency entry.
            if let Some(requests) = record["requests"].as_object_mut() {
                for entry in requests.values_mut().filter_map(Value::as_object_mut) {
                    entry.remove("prompt");
                }
            }
        } else {
            record["history"] = json!([]);
            record["result"] = json!("");
        }
        records.insert(id, record);
    }
    Ok(records)
}
fn registry_metadata(record: &Value) -> Value {
    if record["native_adapter"] == true {
        let mut metadata = json!({});
        for key in [
            "session_id",
            "turn_id",
            "workspace",
            "agent",
            "native_adapter",
            "native_session_id",
            "native_settings",
            "effective_options",
            "protocol_version",
            "version",
            "models",
            "runtimeMode",
            "codex_created",
            "native_cursor",
            "native_message_id",
            "native_run_id",
            "messages",
            "previous_turns",
            "unresolved_turn_ids",
            "requests",
            "queue",
            "queue_pause",
            "receipts",
            "status",
            "stop_reason",
            "result",
            "archived",
            "capabilities",
            "unavailable_reason",
            "question",
            "question_event_pending",
            "created_at",
        ] {
            if let Some(value) = record.get(key) {
                metadata[key] = value.clone();
            }
        }
        return metadata;
    }
    json!({
        "session_id": record["session_id"], "turn_id": record["turn_id"],
        "workspace": record["workspace"], "agent": record["agent"], "runtimeMode": record["runtimeMode"],
        "acp_session_id": record["acp_session_id"], "native_id_verified": record["native_id_verified"],
        "status": record["status"],
        "stop_reason": record["stop_reason"].as_str().filter(|reason| known_stop_reason(reason)),
        "opencode_managed": record["opencode_managed"],
        "archived": record["archived"], "unresolved_turn_ids": record["unresolved_turn_ids"],
        "reconciliation": record["reconciliation"],
        "receipts": record["receipts"],
        "queue": record["queue"],
        "queue_pause": record["queue_pause"],
        "created_at": record["created_at"]
    })
}
fn save_registry(
    database: &mut Connection,
    records: &SessionRecords,
    before: &BTreeMap<String, Option<Value>>,
) -> rusqlite::Result<()> {
    let changed: Vec<_> = before
        .iter()
        .filter_map(|(id, old)| {
            let current = records.get(id).map(registry_metadata);
            (current != *old).then_some((id, current))
        })
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let transaction = database.transaction()?;
    for (id, metadata) in changed {
        match metadata {
            Some(metadata) => {
                transaction.execute("INSERT INTO sessions (id, metadata) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET metadata = excluded.metadata", rusqlite::params![id, metadata.to_string()])?;
            }
            None => {
                transaction.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
            }
        }
    }
    transaction.commit()
}
