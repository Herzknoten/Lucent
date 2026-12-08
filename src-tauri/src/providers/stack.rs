//! "My stack" providers: Todoist tasks, GitHub pull requests with CI state, ntfy alerts and
//! generic Stack feeds (any HTTPS JSON endpoint speaking the small feed contract below).
//!
//! Network code is thin; the parsers are pure functions with unit tests, so the payloads the
//! widgets receive stay stable whatever the upstream APIs add.
//!
//! Stack feed contract (every field optional):
//! ```json
//! { "title": "Backlog", "value": 12, "unit": "open", "status": "ok|warn|alert|idle",
//!   "detail": "3 due today", "url": "https://…",
//!   "items": [{ "title": "…", "detail": "…", "status": "warn", "url": "https://…" }] }
//! ```

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::api_poller::{CLIENT, R, send_json};

/// Most items a widget flyout lists; the counts still cover everything.
const MAX_ITEMS: usize = 25;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct StackFeed {
    pub id: String,
    pub name: String,
    pub url: String,
}

/// https:// anywhere, plain http only to this machine.
pub fn url_allowed(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1")
}

fn s(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(x) => Some(x.trim().to_string()).filter(|x| !x.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn status_word(raw: Option<String>) -> &'static str {
    match raw.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("alert" | "error" | "red" | "fail" | "failure" | "down") => "alert",
        Some("warn" | "warning" | "amber" | "yellow" | "degraded") => "warn",
        Some("idle" | "muted" | "none") => "idle",
        _ => "ok",
    }
}

fn safe_url(raw: Option<String>) -> Value {
    match raw {
        Some(u) if u.starts_with("https://") || u.starts_with("http://") => Value::String(u),
        _ => Value::Null,
    }
}

// ---------------------------------------------------------------------------------------------
// Todoist (API v1)
// ---------------------------------------------------------------------------------------------

/// Today's and overdue tasks, oldest due first, then by priority (Todoist's p1 = 4).
pub fn parse_todoist(v: &Value, today: &str) -> Value {
    let list = v.get("results").or(Some(v)).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut tasks: Vec<Value> = list
        .iter()
        .filter_map(|t| {
            let id = s(t, "id")?;
            let content = s(t, "content")?;
            let due = t.get("due").and_then(|d| s(d, "date")).unwrap_or_default();
            let day: String = due.chars().take(10).collect();
            let overdue = !day.is_empty() && day.as_str() < today;
            let priority = t.get("priority").and_then(Value::as_u64).unwrap_or(1);
            Some(json!({
                "id": id,
                "content": content,
                "due": if due.is_empty() { Value::Null } else { Value::String(due) },
                "overdue": overdue,
                "priority": priority,
                "url": format!("https://app.todoist.com/app/task/{}", s(t, "id").unwrap_or_default()),
            }))
        })
        .collect();
    tasks.sort_by(|a, b| {
        let key = |t: &Value| (!t["overdue"].as_bool().unwrap_or(false), std::cmp::Reverse(t["priority"].as_u64().unwrap_or(1)));
        key(a).cmp(&key(b))
    });
    let overdue = tasks.iter().filter(|t| t["overdue"].as_bool() == Some(true)).count();
    let total = tasks.len();
    tasks.truncate(MAX_ITEMS);
    json!({ "total": total, "overdue": overdue, "tasks": tasks })
}

pub async fn fetch_todoist(token: &str, filter: &str, today: &str) -> R<Value> {
    let query = if filter.trim().is_empty() { "today | overdue" } else { filter.trim() };
    let v = send_json(CLIENT.get("https://api.todoist.com/api/v1/tasks/filter").bearer_auth(token).query(&[("query", query), ("limit", "100")])).await?;
    Ok(parse_todoist(&v, today))
}

pub async fn todoist_close(token: &str, id: &str) -> R<()> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("invalid task id".into());
    }
    let resp = CLIENT
        .post(format!("https://api.todoist.com/api/v1/tasks/{id}/close"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("network error: {e}"))?;
    if resp.status().is_success() { Ok(()) } else { Err(format!("HTTP {}", resp.status().as_u16())) }
}

// ---------------------------------------------------------------------------------------------
// GitHub pull requests + CI
// ---------------------------------------------------------------------------------------------

const PR_QUERY: &str = r#"query {
  mine: search(query: "is:open is:pr author:@me archived:false sort:updated-desc", type: ISSUE, first: 25) {
    issueCount
    nodes { ... on PullRequest { number title url isDraft reviewDecision repository { nameWithOwner }
      commits(last: 1) { nodes { commit { statusCheckRollup { state } } } } } }
  }
  review: search(query: "is:open is:pr review-requested:@me archived:false", type: ISSUE, first: 1) { issueCount }
}"#;

fn ci_state(raw: Option<&str>) -> &'static str {
    match raw {
        Some("SUCCESS") => "pass",
        Some("FAILURE" | "ERROR") => "fail",
        Some("PENDING" | "EXPECTED") => "running",
        _ => "none",
    }
}

pub fn parse_github_prs(v: &Value) -> R<Value> {
    if let Some(err) = v.pointer("/errors/0/message").and_then(Value::as_str) {
        return Err(err.to_string());
    }
    let mine = v.pointer("/data/mine").ok_or("no pull requests in response")?;
    let prs: Vec<Value> = mine
        .get("nodes")
        .and_then(Value::as_array)
        .map(|nodes| {
            nodes
                .iter()
                .filter(|n| n.get("number").is_some())
                .map(|n| {
                    let ci = ci_state(n.pointer("/commits/nodes/0/commit/statusCheckRollup/state").and_then(Value::as_str));
                    json!({
                        "number": n["number"],
                        "title": n["title"],
                        "url": n["url"],
                        "repo": n.pointer("/repository/nameWithOwner").cloned().unwrap_or(Value::Null),
                        "draft": n["isDraft"].as_bool().unwrap_or(false),
                        "review": n["reviewDecision"].as_str().map(str::to_ascii_lowercase),
                        "ci": ci,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let count = |state: &str| prs.iter().filter(|p| p["ci"] == state).count();
    Ok(json!({
        "open": mine.get("issueCount").and_then(Value::as_u64).unwrap_or(prs.len() as u64),
        "failing": count("fail"),
        "running": count("running"),
        "reviewRequested": v.pointer("/data/review/issueCount").and_then(Value::as_u64).unwrap_or(0),
        "prs": prs,
    }))
}

pub async fn fetch_github_prs(token: &str) -> R<Value> {
    let v = send_json(CLIENT.post("https://api.github.com/graphql").bearer_auth(token).json(&json!({ "query": PR_QUERY }))).await?;
    parse_github_prs(&v)
}

// ---------------------------------------------------------------------------------------------
// ntfy alerts
// ---------------------------------------------------------------------------------------------

/// ntfy's poll endpoint answers newline-delimited JSON; keep `message` events, newest first.
pub fn parse_ntfy(ndjson: &str) -> Value {
    let mut messages: Vec<Value> = ndjson
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|m| m.get("event").and_then(Value::as_str) == Some("message"))
        .map(|m| {
            json!({
                "id": s(&m, "id").unwrap_or_default(),
                "time": m.get("time").and_then(Value::as_i64).unwrap_or(0),
                "topic": s(&m, "topic"),
                "title": s(&m, "title"),
                "message": s(&m, "message").unwrap_or_default(),
                "priority": m.get("priority").and_then(Value::as_u64).unwrap_or(3),
                "tags": m.get("tags").cloned().unwrap_or(json!([])),
                "url": safe_url(s(&m, "click")),
            })
        })
        .collect();
    messages.sort_by_key(|m| std::cmp::Reverse(m["time"].as_i64().unwrap_or(0)));
    messages.truncate(MAX_ITEMS);
    json!({ "messages": messages })
}

/// `topics` is one or more topic names separated by commas (ntfy subscribes to all in one call).
pub async fn fetch_ntfy(server: &str, topics: &str, token: Option<&str>, since: &str) -> R<Value> {
    let server = server.trim().trim_end_matches('/');
    let server = if server.is_empty() { "https://ntfy.sh" } else { server };
    if !url_allowed(server) {
        return Err("the ntfy server must be https:// (or localhost)".into());
    }
    let topics: Vec<&str> = topics.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
    if topics.iter().any(|t| !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
        return Err("ntfy topics may only use letters, digits, - and _".into());
    }
    let mut req = CLIENT.get(format!("{server}/{}/json", topics.join(","))).query(&[("poll", "1"), ("since", since)]);
    if let Some(token) = token {
        req = req.bearer_auth(token);
    }
    let resp = req.send().await.map_err(|e| format!("network error: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    Ok(parse_ntfy(&text))
}

// ---------------------------------------------------------------------------------------------
// Stack feeds
// ---------------------------------------------------------------------------------------------

pub fn parse_feed(v: &Value) -> Value {
    let items: Vec<Value> = v
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_ITEMS)
                .filter_map(|i| {
                    let title = s(i, "title").or_else(|| s(i, "label"))?;
                    Some(json!({ "title": title, "detail": s(i, "detail"), "status": status_word(s(i, "status")), "url": safe_url(s(i, "url")) }))
                })
                .collect()
        })
        .unwrap_or_default();
    let total_items = v.get("items").and_then(Value::as_array).map_or(0, Vec::len);
    json!({
        "title": s(v, "title"),
        "value": s(v, "value"),
        "unit": s(v, "unit"),
        "status": status_word(s(v, "status")),
        "detail": s(v, "detail"),
        "url": safe_url(s(v, "url")),
        "items": items,
        "totalItems": total_items,
    })
}

/// `headers_json` (one secret for all feeds): `{ "<feed id>": { "Header-Name": "value" } }`.
pub fn feed_headers(headers_json: Option<&str>) -> HashMap<String, HashMap<String, String>> {
    headers_json.and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
}

pub async fn fetch_feed(feed: &StackFeed, headers: Option<&HashMap<String, String>>) -> R<Value> {
    let url = feed.url.trim();
    if !url_allowed(url) {
        return Err("feed URL must be https:// (or localhost)".into());
    }
    let mut req = CLIENT.get(url).header("Accept", "application/json");
    for (name, value) in headers.into_iter().flatten() {
        req = req.header(name.as_str(), value.as_str());
    }
    Ok(parse_feed(&send_json(req).await?))
}

pub async fn fetch_feeds(feeds: &[StackFeed], headers_json: Option<&str>) -> Value {
    let headers = feed_headers(headers_json);
    let mut out = Vec::with_capacity(feeds.len());
    for feed in feeds.iter().filter(|f| !f.url.trim().is_empty()) {
        let name = if feed.name.trim().is_empty() { feed.id.clone() } else { feed.name.clone() };
        out.push(match fetch_feed(feed, headers.get(&feed.id)).await {
            Ok(data) => json!({ "id": feed.id, "name": name, "data": data, "error": Value::Null }),
            Err(e) => json!({ "id": feed.id, "name": name, "data": Value::Null, "error": e }),
        });
    }
    json!({ "feeds": out })
}

// ---------------------------------------------------------------------------------------------
// Simulation (Settings › Simulation and the widget picker previews)
// ---------------------------------------------------------------------------------------------

pub fn simulate(id: &str) -> Option<Value> {
    let now = chrono::Utc::now().timestamp();
    Some(match id {
        "todoist" => json!({ "total": 5, "overdue": 1, "tasks": [
            { "id": "1", "content": "Send follow-up to recruiter", "due": "2026-01-01", "overdue": true, "priority": 4, "url": "https://app.todoist.com" },
            { "id": "2", "content": "Problem set 6", "due": "2026-12-31", "overdue": false, "priority": 3, "url": "https://app.todoist.com" },
            { "id": "3", "content": "Book flight home", "due": "2026-12-31", "overdue": false, "priority": 1, "url": "https://app.todoist.com" },
        ]}),
        "github_prs" => json!({ "open": 4, "failing": 1, "running": 1, "reviewRequested": 2, "prs": [
            { "number": 412, "title": "Stack widgets", "url": "https://github.com", "repo": "you/app", "draft": false, "review": "approved", "ci": "pass" },
            { "number": 409, "title": "Fix flaky sync test", "url": "https://github.com", "repo": "you/app", "draft": false, "review": null, "ci": "fail" },
            { "number": 401, "title": "Lazy-load locales", "url": "https://github.com", "repo": "you/web", "draft": true, "review": null, "ci": "running" },
        ]}),
        "ntfy" => json!({ "messages": [
            { "id": "a", "time": now - 600, "topic": "alerts", "title": "Disk 85% on build box", "message": "/ is at 85%", "priority": 4, "tags": ["warning"], "url": null },
            { "id": "b", "time": now - 7200, "topic": "alerts", "title": "Backup finished", "message": "Nightly backup OK", "priority": 2, "tags": [], "url": null },
        ]}),
        "stack_feeds" => json!({ "feeds": [{ "id": "sample", "name": "Backlog", "error": null, "data": parse_feed(&json!({
            "title": "Backlog", "value": 7, "unit": "open", "status": "warn", "detail": "2 due today",
            "items": [{ "title": "Reply to Jane", "detail": "due today", "status": "warn" }, { "title": "Update tracker", "status": "ok" }]
        })) }] }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todoist_sorts_overdue_then_priority() {
        let v = json!({ "results": [
            { "id": "a", "content": "later", "priority": 1, "due": { "date": "2026-12-07" } },
            { "id": "b", "content": "urgent", "priority": 4, "due": { "date": "2026-12-07T09:00:00" } },
            { "id": "c", "content": "late", "priority": 1, "due": { "date": "2026-12-01" } },
            { "content": "no id" }
        ], "next_cursor": null });
        let out = parse_todoist(&v, "2026-12-07");
        assert_eq!(out["total"], 3);
        assert_eq!(out["overdue"], 1);
        let order: Vec<&str> = out["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(order, ["c", "b", "a"]);
    }

    #[test]
    fn github_prs_count_ci_states() {
        let v = json!({ "data": {
            "mine": { "issueCount": 3, "nodes": [
                { "number": 1, "title": "a", "url": "u", "isDraft": false, "reviewDecision": "APPROVED", "repository": { "nameWithOwner": "o/r" },
                  "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "FAILURE" } } }] } },
                { "number": 2, "title": "b", "url": "u", "isDraft": true, "reviewDecision": null, "repository": { "nameWithOwner": "o/r" },
                  "commits": { "nodes": [{ "commit": { "statusCheckRollup": null } }] } },
                {}
            ] },
            "review": { "issueCount": 5 }
        }});
        let out = parse_github_prs(&v).unwrap();
        assert_eq!(out["open"], 3);
        assert_eq!(out["failing"], 1);
        assert_eq!(out["reviewRequested"], 5);
        assert_eq!(out["prs"][0]["review"], "approved");
        assert_eq!(out["prs"][1]["ci"], "none");
        assert_eq!(out["prs"].as_array().unwrap().len(), 2);
        assert!(parse_github_prs(&json!({ "errors": [{ "message": "Bad credentials" }] })).is_err());
    }

    #[test]
    fn ntfy_keeps_messages_newest_first() {
        let body = concat!(
            r#"{"id":"o","event":"open","time":1}"#, "\n",
            r#"{"id":"1","event":"message","time":100,"topic":"t","message":"old","click":"javascript:alert(1)"}"#, "\n",
            r#"{"id":"2","event":"message","time":200,"topic":"t","title":"New","message":"new","priority":5,"click":"https://x.dev"}"#, "\n",
            "not json\n"
        );
        let out = parse_ntfy(body);
        let msgs = out["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["id"], "2");
        assert_eq!(msgs[0]["url"], "https://x.dev");
        assert_eq!(msgs[1]["url"], Value::Null);
        assert_eq!(msgs[1]["priority"], 3);
    }

    #[test]
    fn feed_is_lenient_and_safe() {
        let out = parse_feed(&json!({ "value": 12, "status": "WARNING", "url": "file:///c:/x", "items": [
            { "label": "via label", "status": "failure" }, { "detail": "no title" }
        ]}));
        assert_eq!(out["value"], "12");
        assert_eq!(out["status"], "warn");
        assert_eq!(out["url"], Value::Null);
        assert_eq!(out["items"][0]["title"], "via label");
        assert_eq!(out["items"][0]["status"], "alert");
        assert_eq!(out["items"].as_array().unwrap().len(), 1);
        assert_eq!(out["totalItems"], 2);
    }

    #[test]
    fn feed_headers_tolerate_garbage() {
        assert!(feed_headers(Some("nope")).is_empty());
        assert!(feed_headers(None).is_empty());
        let h = feed_headers(Some(r#"{"rec":{"CF-Access-Client-Id":"x"}}"#));
        assert_eq!(h["rec"]["CF-Access-Client-Id"], "x");
    }

    #[test]
    fn urls_must_be_https_or_local() {
        assert!(url_allowed("https://a.b"));
        assert!(url_allowed("http://localhost:8080/x"));
        assert!(!url_allowed("http://evil.example"));
        assert!(!url_allowed("file:///c:/"));
    }
}
