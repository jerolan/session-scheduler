//! OpenCode 2.6.4 session forms. Permission requests use a separate API.
use crate::v2::Api;
use serde_json::{json, Value};

const RECOVER: &str = "opencode_recovery_required";

fn form_id(form: &Value) -> Result<&str, String> {
    form["id"]
        .as_str()
        .filter(|id| {
            id.starts_with("frm_")
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .ok_or_else(|| RECOVER.into())
}

fn question(form: &Value) -> Option<Value> {
    let fields = form["fields"].as_array()?;
    let mut questions = Vec::new();
    for field in fields {
        if field["hidden"] == true
            || field.get("when").is_some()
            || !matches!(
                field["type"].as_str(),
                Some("string" | "boolean" | "integer" | "number" | "multiselect")
            )
        {
            return None;
        }
        let key = field["key"].as_str()?;
        let title = field["title"]
            .as_str()
            .or(form["title"].as_str())
            .unwrap_or(key);
        let mut prompt = field.clone();
        prompt["question"] = json!(title);
        if prompt["options"].is_null() {
            prompt["options"] = json!([]);
        }
        questions.push(prompt);
    }
    (!questions.is_empty()).then(
        || json!({"id":form["id"],"title":form["title"],"questions":questions,"status":"pending"}),
    )
}

fn detail(api: &Api, session: &str, id: &str) -> Result<Value, String> {
    let form = api.data(&format!("/api/session/{session}/form/{id}"), None)?;
    if form["sessionID"] != session || form["id"] != id {
        return Err(RECOVER.into());
    }
    Ok(form)
}

pub(crate) fn reconcile(
    api: &Api,
    session: &str,
    pending: &mut Value,
    emit: &mut impl FnMut(Value) -> bool,
) -> Result<(), String> {
    // Expose only that a local decision is pending. Never return a permission
    // request as a form or expose an approval endpoint through MCP.
    let permissions = api.data(&format!("/api/session/{session}/permission"), None)?;
    let waiting = permissions
        .as_array()
        .ok_or(RECOVER)?
        .iter()
        .any(|v| v["sessionID"] == session);
    if !emit(json!({"permission_pending":waiting})) {
        return Err("opencode_cancelled".into());
    }
    let list = api.data(&format!("/api/session/{session}/form"), None)?;
    let forms = list.as_array().ok_or(RECOVER)?;
    if pending["status"] == "pending" {
        let id = form_id(pending)?;
        if forms
            .iter()
            .any(|f| f["sessionID"] == session && f["id"] == id)
        {
            return Ok(());
        }
        // Absence alone never proves a resolution, including after a restart.
        let form = detail(api, session, id)?;
        match form["state"]["status"].as_str() {
            Some("pending") => return Ok(()),
            Some("answered") => {
                pending["answered_by"] = json!("OpenCode");
                pending["answer"] = form["state"]["answer"].clone();
            }
            Some("cancelled") => {}
            _ => return Err(RECOVER.into()),
        }
        pending["status"] = form["state"]["status"].clone();
        if !emit(json!({"question":pending})) {
            return Err("opencode_cancelled".into());
        }
    }
    if let Some(q) = forms
        .iter()
        .filter(|f| f["sessionID"] == session && form_id(f).is_ok() && f["id"] != pending["id"])
        .find_map(question)
    {
        *pending = q;
        if !emit(json!({"question":pending})) {
            return Err("opencode_cancelled".into());
        }
    }
    Ok(())
}

// Reject unknown keys, wrong types and unavailable choices before sending.
// OpenCode also enforces its own field constraints (formats, patterns, etc.).
fn accepts(field: &Value, value: &Value) -> bool {
    let allowed = |s: &str| {
        field["custom"] == true
            || field["options"]
                .as_array()
                .is_none_or(|options| options.is_empty() || options.iter().any(|o| o["value"] == s))
    };
    match field["type"].as_str() {
        Some("string") => value.as_str().is_some_and(allowed),
        Some("boolean") => value.is_boolean(),
        Some("number") => value.is_number(),
        Some("integer") => value.is_i64() || value.is_u64(),
        Some("multiselect") => value
            .as_array()
            .is_some_and(|values| values.iter().all(|v| v.as_str().is_some_and(allowed))),
        _ => false,
    }
}

pub(crate) fn answer(row: &Value, args: &Value) -> Result<Value, String> {
    let mut q = row["question"].clone();
    let id = form_id(&q)?;
    let session = row["native_session_id"].as_str().ok_or(RECOVER)?;
    let workspace = std::path::Path::new(row["workspace"].as_str().ok_or(RECOVER)?);
    let answer = args["answer"].as_object().ok_or(RECOVER)?;
    let fields = q["questions"].as_array().ok_or(RECOVER)?;
    if answer.is_empty()
        || answer.iter().any(|(key, value)| {
            !fields
                .iter()
                .any(|f| f["key"] == key.as_str() && accepts(f, value))
        })
        || fields.iter().any(|f| {
            f["required"] == true && !answer.contains_key(f["key"].as_str().unwrap_or_default())
        })
    {
        return Err("invalid_answer".into());
    }
    let api = Api::new()?;
    api.session(workspace, Some(session), "", crate::mode::RuntimeMode::Supervised)?;
    let form = detail(&api, session, id)?;
    if form["state"]["status"] != "pending" || question(&form).as_ref() != Some(&q) {
        return Err(RECOVER.into());
    }
    let response = api.request(
        &format!("/api/session/{session}/form/{id}/reply"),
        Some(json!({"answer":answer})),
    )?;
    if response.status() != reqwest::StatusCode::NO_CONTENT {
        return Err(RECOVER.into());
    }
    q["status"] = json!("answered");
    q["answered_by"] = json!("Dot");
    q["answer"] = json!(answer);
    Ok(q)
}
