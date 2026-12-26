//! Portable settings (Richard's move to a new laptop, 2026-12): everything that makes Herzbar his, in one file he can
//! carry over (`export`), and back (`import`).
//!
//! - The backend's own state: settings, widget layout, pinned apps (`lucent.db`).
//! - The pages' browser storage (`lucent.*` / `winglass.*` keys: the Dell power cache, sync-folder grouping, the mini
//!   player's place, graph ranges, timers, AI usage history, alert history…). WebView storage does not move with a
//!   copied profile, so the dock mirrors those keys here (`set_web_state`), and a fresh install writes them back
//!   before its first render (`web_state`).
//!
//! Secrets (tokens, keys) are DPAPI-encrypted for this Windows account and never exported: they are entered again.

use serde::Serialize;
use serde_json::{Map, Value};

use super::db::Db;

const WEB_STATE: &str = "web_state";
/// Set by an import: the next page start overwrites its browser storage with the imported keys.
const WEB_STATE_FORCE: &str = "web_state_force";
/// Not "1": until build 236 no page ever cleared that, so an old import was still being applied at every start. A "1"
/// found now is that import, long applied.
const FORCED: &str = "import";
const KIND: &str = "lucent-settings";
const MAX_WEB_STATE: usize = 4 * 1024 * 1024;
/// Backend rows carried by an export, as stored. Not carried: caches (weather, prayer times, app index), clipboard pins
/// (they can hold passwords) and the file shelf (paths of this PC).
const ROWS: [&str; 8] = ["settings", "layout", "pinned_apps", "calendar_local_events", "google_calendars_shown", "syncthing_autopause", "brightness_schedule", "sticky_notes"];

/// What an export file holds, checked.
#[derive(Debug, Default, PartialEq)]
pub struct Unbundled {
    /// (kv key, value as stored).
    pub rows: Vec<(String, String)>,
    pub web: Map<String, Value>,
    /// (note id, content).
    pub notes: Vec<(String, String)>,
    /// (list, text, done, position, created_at).
    pub todos: Vec<(String, String, bool, i64, i64)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebState {
    pub items: Map<String, Value>,
    /// Overwrite the page's own values (right after an import), not only fill missing ones.
    pub force: bool,
}

/// Only the app's own keys travel.
pub fn portable_key(key: &str) -> bool {
    const PREFIXES: [&str; 3] = ["lucent.", "winglass.", "wg-ai-burn-"];
    PREFIXES.iter().any(|p| key.starts_with(p)) && key.len() <= 200
}

pub fn web_state(db: &Db) -> WebState {
    let items = db.kv_get(WEB_STATE).and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok()).unwrap_or_default();
    WebState { items, force: db.kv_get(WEB_STATE_FORCE).is_some_and(|v| v == FORCED) }
}

pub fn ack_web_state(db: &Db) {
    let _ = db.kv_set(WEB_STATE_FORCE, "0");
}

/// Keeps the portable keys of `items` (string values, as browser storage holds them).
pub fn clean_items(items: Map<String, Value>) -> Map<String, Value> {
    items.into_iter().filter(|(k, v)| portable_key(k) && v.is_string()).collect()
}

pub fn set_web_state(db: &Db, items: Map<String, Value>) -> Result<(), String> {
    if web_state(db).force {
        // An import is waiting for the next page start: the closing page's mirror must not overwrite it.
        return Ok(());
    }
    let text = serde_json::to_string(&clean_items(items)).map_err(|e| e.to_string())?;
    if text.len() > MAX_WEB_STATE {
        return Err("the page storage is too large to keep".into());
    }
    db.kv_set(WEB_STATE, &text).map_err(|e| e.to_string())
}

/// The export document.
pub fn bundle(db: &Db, app_version: &str, now: &str) -> Value {
    let mut rows = Map::new();
    for key in ROWS {
        if let Some(raw) = db.kv_get(key) {
            rows.insert(key.to_string(), serde_json::from_str::<Value>(&raw).unwrap_or(Value::String(raw)));
        }
    }
    serde_json::json!({
        "kind": KIND,
        "version": 1,
        "exportedAt": now,
        "app": app_version,
        "rows": rows,
        "webState": Value::Object(web_state(db).items),
        "notes": db.all_notes().unwrap_or_default().into_iter()
            .map(|(id, content)| serde_json::json!({ "id": id, "content": content })).collect::<Vec<_>>(),
        "todos": db.all_todos().unwrap_or_default().into_iter()
            .map(|t| serde_json::json!({ "list": t.list_id, "text": t.text, "done": t.done, "position": t.position, "createdAt": t.created_at }))
            .collect::<Vec<_>>(),
    })
}

/// Checks an export document and returns (rows to store as text, web state).
pub fn unbundle(text: &str) -> Result<Unbundled, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "this is not a Herzbar settings file".to_string())?;
    if v.get("kind").and_then(Value::as_str) != Some(KIND) {
        return Err("this is not a Herzbar settings file".into());
    }
    if v.get("version").and_then(Value::as_u64).unwrap_or(0) > 1 {
        return Err("this settings file comes from a newer Herzbar: update Herzbar first".into());
    }
    let mut rows = Vec::new();
    if let Some(map) = v.get("rows").and_then(Value::as_object) {
        for key in ROWS {
            if let Some(val) = map.get(key) {
                let raw = match val {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                rows.push((key.to_string(), raw));
            }
        }
    }
    if !rows.iter().any(|(k, _)| k == "settings") {
        return Err("this settings file has no settings in it".into());
    }
    let web = v.get("webState").and_then(Value::as_object).cloned().map(clean_items).unwrap_or_default();
    let list = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let notes = list("notes")
        .iter()
        .filter_map(|n| Some((n.get("id")?.as_str()?.to_string(), n.get("content")?.as_str()?.to_string())))
        .collect();
    let todos = list("todos")
        .iter()
        .filter_map(|t| {
            Some((
                t.get("list")?.as_str()?.to_string(),
                t.get("text")?.as_str()?.to_string(),
                t.get("done").and_then(Value::as_bool).unwrap_or(false),
                t.get("position").and_then(Value::as_i64).unwrap_or(0),
                t.get("createdAt").and_then(Value::as_i64).unwrap_or(0),
            ))
        })
        .collect();
    Ok(Unbundled { rows, web, notes, todos })
}

/// Stores an imported file; Herzbar restarts afterwards to load it everywhere.
pub fn import(db: &Db, text: &str) -> Result<(), String> {
    let Unbundled { rows, web, notes, todos } = unbundle(text)?;
    for (key, raw) in &rows {
        if key == "settings" {
            // Through the same parser as at start (migrations, caps): a file that does not parse is refused here.
            if serde_json::from_str::<super::settings::Settings>(raw).is_err() {
                return Err("the settings in this file could not be read".into());
            }
        }
    }
    for (key, raw) in rows {
        db.kv_set(&key, &raw).map_err(|e| e.to_string())?;
    }
    for (id, content) in &notes {
        db.save_note(id, content).map_err(|e| e.to_string())?;
    }
    db.replace_todo_lists(&todos).map_err(|e| e.to_string())?;
    ack_web_state(db);
    set_web_state(db, web)?;
    db.kv_set(WEB_STATE_FORCE, FORCED).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{clean_items, portable_key, unbundle};
    use serde_json::json;

    #[test]
    fn only_the_apps_own_string_keys_travel() {
        assert!(portable_key("lucent.dell.settings") && portable_key("winglass.av.tab") && portable_key("wg-ai-burn-claude"));
        assert!(!portable_key("ai-cache") && !portable_key("other.key"));
        let m = json!({"lucent.a": "1", "winglass.b": "x", "other": "y", "lucent.n": 3}).as_object().unwrap().clone();
        let kept = clean_items(m);
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn unbundle_checks_kind_version_and_settings() {
        assert!(unbundle("{}").is_err());
        assert!(unbundle("not json").is_err());
        assert!(unbundle(&json!({"kind": "lucent-settings", "version": 2, "rows": {"settings": {}}}).to_string()).unwrap_err().contains("newer"));
        assert!(unbundle(&json!({"kind": "lucent-settings", "version": 1, "rows": {}}).to_string()).is_err());
        let u = unbundle(
            &json!({"kind": "lucent-settings", "version": 1, "rows": {"settings": {"theme": "x"}, "layout": "[1]", "secrets": "no"},
                "webState": {"lucent.k": "v", "bad": "z"},
                "notes": [{"id": "n1", "content": "hi"}, {"id": 3}],
                "todos": [{"list": "a", "text": "t", "done": true, "position": 2, "createdAt": 9}, {"text": "no list"}]})
            .to_string(),
        )
        .unwrap();
        assert_eq!(u.rows, vec![("settings".to_string(), r#"{"theme":"x"}"#.to_string()), ("layout".to_string(), "[1]".to_string())]);
        assert_eq!(u.web.len(), 1);
        assert_eq!(u.notes, vec![("n1".to_string(), "hi".to_string())]);
        assert_eq!(u.todos, vec![("a".to_string(), "t".to_string(), true, 2, 9)]);
    }
}
