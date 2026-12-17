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

/// https:// to any host, plain http only to this machine. Parsed, not prefix-matched:
/// `http://localhost.example` is a remote host.
pub fn url_allowed(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url.trim()) else { return false };
    match u.scheme() {
        "https" => u.host_str().is_some_and(|h| !h.is_empty()),
        "http" => matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    }
}

/// Requests that carry user secrets (feed headers, ntfy topic and token) never follow redirects:
/// reqwest strips only standard auth headers on a cross-origin hop, not custom ones such as
/// Cloudflare Access service tokens. A redirect shows as an HTTP 3xx error instead.
static NO_REDIRECT: once_cell::sync::Lazy<reqwest::Client> = once_cell::sync::Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Herzbar/", env!("CARGO_PKG_VERSION"), " (Windows)"))
        .build()
        .expect("build HTTP client")
});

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

/// The filter's comma-separated sections (Todoist's own list sections). Commas inside parentheses never split.
pub fn filter_sections(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut cur) = (0i32, String::new());
    for c in query.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth <= 0 => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur);
    out.into_iter().map(|q| q.trim().to_string()).filter(|q| !q.is_empty()).collect()
}

/// A short heading for a section query (Richard's "Now" filter: Due now / Started, due later / Undated).
pub fn section_name(query: &str) -> String {
    let q = query.to_ascii_lowercase();
    if q.contains("no date") {
        "Undated".into()
    } else if q.contains("deadline after") {
        "Started, due later".into()
    } else if q.contains("overdue") || q.contains("today") {
        "Due now".into()
    } else if q.contains("days") || q.contains("tomorrow") || q.contains("week") {
        "Coming up".into()
    } else {
        query.trim().to_string()
    }
}

/// Tasks of a (sectioned) filter: sections in the filter's order, a task only in its first section; within a
/// section priority first (Todoist's p1 = 4), then due time, then deadline. `sections[i]` holds section i's tasks.
pub fn parse_todoist_sections(sections: &[(String, Value)], today: &str) -> Value {
    let mut seen = std::collections::HashSet::new();
    let mut tasks: Vec<(usize, Value)> = Vec::new();
    for (index, (name, v)) in sections.iter().enumerate() {
        let list = v.get("results").or(Some(v)).and_then(Value::as_array).cloned().unwrap_or_default();
        for t in &list {
            let (Some(id), Some(content)) = (s(t, "id"), s(t, "content")) else { continue };
            if !seen.insert(id.clone()) {
                continue;
            }
            let due = t.get("due").and_then(|d| s(d, "date")).unwrap_or_default();
            let day: String = due.chars().take(10).collect();
            let deadline = t.get("deadline").and_then(|d| s(d, "date"));
            // With a deadline the due date is the day to start: only a missed deadline is overdue.
            let overdue = match &deadline {
                Some(d) => d.as_str() < today,
                None => !day.is_empty() && day.as_str() < today,
            };
            let priority = t.get("priority").and_then(Value::as_u64).unwrap_or(1);
            let labels: Vec<Value> = t.get("labels").and_then(Value::as_array).cloned().unwrap_or_default();
            tasks.push((
                index,
                json!({
                    "id": id,
                    "content": content,
                    "due": if due.is_empty() { Value::Null } else { Value::String(due) },
                    "deadline": deadline,
                    "overdue": overdue,
                    "priority": priority,
                    "labels": labels,
                    "section": if sections.len() > 1 { Value::String(name.clone()) } else { Value::Null },
                    "url": format!("https://app.todoist.com/app/task/{id}"),
                }),
            ));
        }
    }
    tasks.sort_by(|(ia, a), (ib, b)| {
        let key = |t: &Value| {
            (
                std::cmp::Reverse(t["priority"].as_u64().unwrap_or(1)),
                // Undated last; a date-only due sorts before that day's timed ones (it is due all day).
                t["due"].as_str().map(String::from).unwrap_or_else(|| "~".into()),
                t["deadline"].as_str().map(String::from).unwrap_or_else(|| "~".into()),
            )
        };
        // « Started, due later »: by deadline (the real due date) after priority.
        let by_deadline = |t: &Value| t["section"].as_str() == Some("Started, due later");
        let k = |t: &Value| {
            let (p, due, deadline) = key(t);
            if by_deadline(t) { (p, deadline, due) } else { (p, due, deadline) }
        };
        ia.cmp(ib).then_with(|| k(a).cmp(&k(b)))
    });
    let tasks: Vec<Value> = tasks.into_iter().map(|(_, t)| t).collect();
    let overdue = tasks.iter().filter(|t| t["overdue"].as_bool() == Some(true)).count();
    let total = tasks.len();
    let mut shown = tasks;
    shown.truncate(MAX_ITEMS);
    json!({ "total": total, "overdue": overdue, "tasks": shown })
}

#[cfg(test)]
/// One flat list (a filter without sections).
pub fn parse_todoist(v: &Value, today: &str) -> Value {
    parse_todoist_sections(&[(String::new(), v.clone())], today)
}

/// A saved filter's name resolves to its live query (Sync API `filters`), cached 10 min; anything else is a query.
static SAVED: parking_lot::Mutex<Option<(std::time::Instant, Vec<(String, String)>)>> = parking_lot::Mutex::new(None);

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

async fn saved_filters(token: &str) -> R<Vec<(String, String)>> {
    if let Some((at, list)) = SAVED.lock().as_ref() {
        if at.elapsed() < std::time::Duration::from_secs(600) {
            return Ok(list.clone());
        }
    }
    let v = send_json(
        CLIENT
            .post("https://api.todoist.com/api/v1/sync")
            .bearer_auth(token)
            .form(&[("sync_token", "*"), ("resource_types", "[\"filters\"]")]),
    )
    .await?;
    let list: Vec<(String, String)> = v
        .get("filters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|f| f.get("is_deleted").and_then(Value::as_bool) != Some(true))
        .filter_map(|f| Some((f.get("item_order").and_then(Value::as_i64).unwrap_or(i64::MAX), s(f, "name")?, s(f, "query")?)))
        .collect::<Vec<_>>()
        .pipe(|mut l| {
            // His own order in Todoist's sidebar.
            l.sort_by_key(|(order, _, _)| *order);
            l.into_iter().map(|(_, name, query)| (name, query)).collect()
        });
    *SAVED.lock() = Some((std::time::Instant::now(), list.clone()));
    Ok(list)
}

/// Looks like a saved filter's name rather than a query: no operators or colons.
pub fn looks_like_name(filter: &str) -> bool {
    !filter.is_empty() && !filter.chars().any(|c| matches!(c, '|' | '&' | '!' | ':' | '(' | ')' | ',' | '@' | '#'))
}

/// Pages of 200 followed through `next_cursor` (at most 5 per section), so counts cover the whole filter. The
/// filter endpoint answers an empty list for a query with a comma, so each section is its own request.
const OLD_DEFAULT: &str = "today | overdue";
/// Richard's saved « Now » filter (his start page; the Daily Panel's Now), used when the saved one cannot be read
/// (Richard, 2026-12-09: Herzbar's Now was less « forgiving »: the old fallback « today | overdue » dropped every
/// undated task). Due date = the day to start, deadline = the real due date; undated tasks count unless @later.
pub const NOW_QUERY: &str =
    "(overdue | today) & no deadline | deadline before: tomorrow, (overdue | today) & deadline after: today, no date & !@later";

pub async fn fetch_todoist(token: &str, filter: &str, today: &str) -> R<Value> {
    // The old default (and an empty field) prefer a saved filter named "Now" when the account has one.
    let filter = match filter.trim() {
        "" | OLD_DEFAULT => "Now",
        f => f,
    };
    let mut query = filter.to_string();
    if filter.eq_ignore_ascii_case("Now") {
        query = NOW_QUERY.into();
    }
    if looks_like_name(filter) {
        let saved = saved_filters(token).await.unwrap_or_default();
        if let Some((_, q)) = saved.iter().find(|(name, _)| name.eq_ignore_ascii_case(filter)) {
            query = q.clone();
        } else if !filter.eq_ignore_ascii_case("Now") && !matches!(filter.to_ascii_lowercase().as_str(), "today" | "overdue" | "tomorrow") {
            return Err(format!("no saved Todoist filter named \"{filter}\""));
        }
    }
    let parts: Vec<(String, String)> = filter_sections(&query).into_iter().map(|q| (section_name(&q), q)).collect();
    let sections = fetch_sections(token, &parts).await?;
    Ok(parse_todoist_sections(&sections, today))
}

/// Each (heading, query) fetched on its own (the filter endpoint answers [] for a query with a comma), up to 5 pages
/// of 200.
async fn fetch_sections(token: &str, parts: &[(String, String)]) -> R<Vec<(String, Value)>> {
    let mut sections = Vec::new();
    for (name, part) in parts {
        let mut all: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..5 {
            let mut params = vec![("query", part.clone()), ("limit", "200".to_string())];
            if let Some(c) = &cursor {
                params.push(("cursor", c.clone()));
            }
            let v = send_json(CLIENT.get("https://api.todoist.com/api/v1/tasks/filter").bearer_auth(token).query(&params)).await?;
            all.extend(v.get("results").and_then(Value::as_array).cloned().unwrap_or_default());
            cursor = v.get("next_cursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(String::from);
            if cursor.is_none() {
                break;
            }
        }
        sections.push((name.clone(), json!({ "results": all })));
    }
    Ok(sections)
}

// The flyout's filter chips (Richard, 2026-12-09: « change to diff filters just like the daily dashboard »): Now first,
// then the Daily Panel's own tabs (Inbox, Today with Overdue / Today, Next by day; its Projects tab is left out, the
// account has only Inbox), then his other saved filters in his order. Read-only: nothing is created or edited.

/// Built-in views: key, label.
pub const BUILTIN_VIEWS: [(&str, &str); 3] = [("inbox", "Inbox"), ("today", "Today"), ("next", "Next")];

/// The chips: (key, label). Saved filters' keys are `saved:<name>`; "Now" is the tile's own filter.
pub fn view_list(saved: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = vec![("now".to_string(), "Now".to_string())];
    out.extend(BUILTIN_VIEWS.iter().map(|(k, l)| (k.to_string(), l.to_string())));
    for (name, _) in saved {
        if name.eq_ignore_ascii_case("now") || out.iter().any(|(_, l)| l.eq_ignore_ascii_case(name)) {
            continue;
        }
        out.push((format!("saved:{name}"), name.clone()));
    }
    out
}

pub async fn todoist_views(token: &str) -> R<Vec<(String, String)>> {
    Ok(view_list(&saved_filters(token).await.unwrap_or_default()))
}

/// « Tomorrow », « Thu, Dec 11 »: the Next view's day headings.
pub fn day_heading(day: &str, today: &str) -> String {
    use chrono::NaiveDate;
    let (Ok(d), Ok(t)) = (NaiveDate::parse_from_str(day, "%Y-%m-%d"), NaiveDate::parse_from_str(today, "%Y-%m-%d")) else { return day.to_string() };
    if d == t.succ_opt().unwrap_or(t) { "Tomorrow".into() } else { d.format("%a, %b %-d").to_string() }
}

/// Next: one heading per day, days in order, then priority, then time (like the Daily Panel's day groups).
pub fn group_by_day(mut parsed: Value, today: &str) -> Value {
    if let Some(tasks) = parsed.get_mut("tasks").and_then(Value::as_array_mut) {
        tasks.sort_by(|a, b| {
            let day = |t: &Value| t["due"].as_str().unwrap_or("~").chars().take(10).collect::<String>();
            day(a).cmp(&day(b)).then(b["priority"].as_u64().cmp(&a["priority"].as_u64())).then(a["due"].as_str().cmp(&b["due"].as_str()))
        });
        for t in tasks.iter_mut() {
            let day: String = t["due"].as_str().unwrap_or("").chars().take(10).collect();
            t["section"] = Value::String(day_heading(&day, today));
        }
    }
    parsed
}

/// One chip's tasks, in the tile's format.
pub async fn fetch_todoist_view(token: &str, key: &str, tile_filter: &str, today: &str) -> R<Value> {
    let parts = |list: &[(&str, &str)]| list.iter().map(|(n, q)| (n.to_string(), q.to_string())).collect::<Vec<_>>();
    match key {
        "now" => fetch_todoist(token, tile_filter, today).await,
        "inbox" => Ok(parse_todoist_sections(&fetch_sections(token, &parts(&[("Inbox", "#Inbox")])).await?, today)),
        "today" => Ok(parse_todoist_sections(&fetch_sections(token, &parts(&[("Overdue", "overdue"), ("Today", "today")])).await?, today)),
        "next" => Ok(group_by_day(parse_todoist_sections(&fetch_sections(token, &parts(&[("Next", "due after: today")])).await?, today), today)),
        k => match k.strip_prefix("saved:") {
            Some(name) => {
                let saved = saved_filters(token).await?;
                let (_, query) = saved.iter().find(|(n, _)| n == name).ok_or_else(|| format!("no saved Todoist filter named \"{name}\""))?;
                let parts: Vec<(String, String)> = filter_sections(query).into_iter().map(|q| (section_name(&q), q)).collect();
                Ok(parse_todoist_sections(&fetch_sections(token, &parts).await?, today))
            }
            None => Err(format!("unknown Tasks view {k}")),
        },
    }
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

/// Quick add (the Now slot): Todoist parses the dates, #project, p1-p4 and @labels in the text itself.
pub async fn todoist_quick_add(token: &str, text: &str) -> R<()> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 500 {
        return Err("a task needs 1 to 500 characters".into());
    }
    let resp = CLIENT
        .post("https://api.todoist.com/api/v1/tasks/quick")
        .bearer_auth(token)
        .json(&json!({ "text": text }))
        .send()
        .await
        .map_err(|e| format!("network error: {e}"))?;
    if resp.status().is_success() { Ok(()) } else { Err(format!("HTTP {}", resp.status().as_u16())) }
}

/// Claude sessions widget: the status endpoint's JSON as is (claude-status: `{"sessions": [...], "sig"}`). https only.
pub async fn claude_sessions(url: &str) -> R<Value> {
    claude_sessions_since(url, None, super::claude_local::approve_key().as_deref()).await
}

/// claude-status's approvals endpoints sit beside `/sessions` (build 158): `…/sessions` -> `…/approvals/<leaf>`.
pub fn approvals_url(sessions_url: &str, leaf: &str) -> Option<String> {
    let url = sessions_url.trim().split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let base = url.strip_suffix("/sessions")?;
    base.starts_with("https://").then(|| format!("{base}/approvals/{leaf}"))
}

/// claude-status's account-limits endpoint beside `/sessions` (build 169): `…/sessions` -> `…/usage`.
pub fn usage_url(sessions_url: &str) -> Option<String> {
    let url = sessions_url.trim().split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let base = url.strip_suffix("/sessions")?;
    base.starts_with("https://").then(|| format!("{base}/usage"))
}

async fn approvals_post(url: &str, leaf: &str, key: Option<&str>, body: Value) -> R<()> {
    let target = approvals_url(url, leaf).ok_or("the Claude sessions URL has no approvals endpoint")?;
    let mut req = CLIENT.post(target).timeout(std::time::Duration::from_secs(8)).json(&body);
    if let Some(k) = key {
        req = req.header("X-Approve-Key", k);
    }
    let res = req.send().await.map_err(|e| e.to_string())?;
    if res.status().is_success() { Ok(()) } else { Err(format!("claude-status answered {}", res.status().as_u16())) }
}

/// Hands this bar's key to claude-status; taken only while its pairing window is open.
pub async fn claude_pair(url: &str, key: &str) -> R<()> {
    approvals_post(url, "pair", None, serde_json::json!({ "key": key })).await
}

/// Answers a session's permission request.
pub async fn claude_decide(url: &str, key: &str, id: &str, allow: bool) -> R<()> {
    approvals_post(url, "decide", Some(key), serde_json::json!({ "id": id, "decision": if allow { "allow" } else { "deny" } })).await
}

/// With `since` (the last answer's `sig`), claude-status holds the request until a session changes (up to 25 s).
pub async fn claude_sessions_since(url: &str, since: Option<&str>, key: Option<&str>) -> R<Value> {
    let url = url.trim();
    if !url.starts_with("https://") {
        return Err("set an https:// status URL in Settings".into());
    }
    let mut req = CLIENT.get(url).timeout(std::time::Duration::from_secs(if since.is_some() { 40 } else { 6 }));
    if let Some(sig) = since {
        req = req.query(&[("since", sig)]);
    }
    if let Some(k) = key {
        req = req.header("X-Approve-Key", k);
    }
    let v = send_json(req).await?;
    if !v.get("sessions").is_some_and(Value::is_array) {
        return Err("the status URL did not answer with sessions".into());
    }
    Ok(v)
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
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_ntfy(ndjson: &str) -> Value {
    json!({ "messages": merge_ntfy(Vec::new(), parse_ntfy_lines(ndjson), i64::MAX) })
}

fn parse_ntfy_lines(ndjson: &str) -> Vec<Value> {
    ndjson
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|m| m.get("event").and_then(Value::as_str) == Some("message"))
        .map(|m| {
            json!({
                "id": s(&m, "id").unwrap_or_default(),
                "time": m.get("time").and_then(Value::as_i64).unwrap_or(0),
                "title": s(&m, "title"),
                "message": s(&m, "message").unwrap_or_default(),
                "priority": m.get("priority").and_then(Value::as_u64).unwrap_or(3),
                "tags": m.get("tags").cloned().unwrap_or(json!([])),
                "url": safe_url(s(&m, "click")),
            })
        })
        .collect()
}

/// New messages over the kept ones: deduplicated by id, newer than `cutoff` (unix s), newest first, bounded.
pub fn merge_ntfy(kept: Vec<Value>, fresh: Vec<Value>, cutoff: i64) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<Value> = fresh
        .into_iter()
        .chain(kept)
        .filter(|m| cutoff == i64::MAX || m["time"].as_i64().unwrap_or(0) > cutoff)
        .filter(|m| seen.insert(m["id"].as_str().unwrap_or_default().to_string()))
        .collect();
    all.sort_by_key(|m| std::cmp::Reverse(m["time"].as_i64().unwrap_or(0)));
    all.truncate(MAX_ITEMS);
    all
}

/// Last poll per subscription: the next one asks only for what is newer (ntfy `since=<unix time>`)
/// instead of re-downloading 24 hours every minute.
struct NtfyCache {
    key: String,
    messages: Vec<Value>,
    newest: i64,
}
static NTFY: once_cell::sync::Lazy<parking_lot::Mutex<Option<NtfyCache>>> = once_cell::sync::Lazy::new(|| parking_lot::Mutex::new(None));

/// `topics` is one or more topic names separated by commas (ntfy subscribes to all in one call).
/// The topic names are secrets: they appear neither in the payload nor in error messages.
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
    let key = format!("{server}|{}", topics.join(","));
    let now = chrono::Utc::now().timestamp();
    let (kept, since) = match NTFY.lock().as_ref() {
        Some(c) if c.key == key && c.newest > 0 => (c.messages.clone(), c.newest.to_string()),
        _ => (Vec::new(), since.to_string()),
    };
    let mut req = NO_REDIRECT.get(format!("{server}/{}/json", topics.join(","))).query(&[("poll", "1"), ("since", since.as_str())]);
    if let Some(token) = token {
        req = req.bearer_auth(token);
    }
    let resp = req.send().await.map_err(|e| format!("network error: {}", e.without_url()))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let messages = merge_ntfy(kept, parse_ntfy_lines(&text), now - 24 * 3600);
    let newest = messages.iter().filter_map(|m| m["time"].as_i64()).max().unwrap_or(0);
    *NTFY.lock() = Some(NtfyCache { key, messages: messages.clone(), newest });
    Ok(json!({ "messages": messages }))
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
    let mut req = NO_REDIRECT.get(url).header("Accept", "application/json");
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
            { "id": "a", "time": now - 600, "title": "Disk 85% on build box", "message": "/ is at 85%", "priority": 4, "tags": ["warning"], "url": null },
            { "id": "b", "time": now - 7200, "title": "Backup finished", "message": "Nightly backup OK", "priority": 2, "tags": [], "url": null },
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
    fn the_approvals_address_sits_beside_sessions_and_is_https_only() {
        assert_eq!(approvals_url("https://h.example:8444/sessions", "decide").as_deref(), Some("https://h.example:8444/approvals/decide"));
        assert_eq!(approvals_url(" https://h.example/x/sessions/?since=1 ", "pair").as_deref(), Some("https://h.example/x/approvals/pair"));
        assert_eq!(approvals_url("http://h.example/sessions", "pair"), None);
        assert_eq!(approvals_url("https://h.example/other", "pair"), None);
    }

    #[test]
    fn todoist_sorts_priority_then_due() {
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
        assert_eq!(order, ["b", "c", "a"]);
    }

    #[test]
    fn tasks_chips_are_now_then_the_daily_panel_tabs_then_saved_filters() {
        let saved = vec![("Now".to_string(), "q".to_string()), ("Ahead".to_string(), "7 days".to_string()), ("Cleanup".to_string(), "no date".to_string()), ("Today".to_string(), "x".to_string())];
        let labels: Vec<String> = view_list(&saved).into_iter().map(|(_, l)| l).collect();
        assert_eq!(labels, ["Now", "Inbox", "Today", "Next", "Ahead", "Cleanup"]);
        assert_eq!(view_list(&saved)[4].0, "saved:Ahead");
    }

    #[test]
    fn next_groups_by_day_in_order() {
        let v = json!({"results": [
            {"id": "a", "content": "later", "due": {"date": "2026-12-13"}, "priority": 4},
            {"id": "b", "content": "low", "due": {"date": "2026-12-10"}, "priority": 1},
            {"id": "c", "content": "high", "due": {"date": "2026-12-10"}, "priority": 4},
        ]});
        let out = group_by_day(parse_todoist(&v, "2026-12-09"), "2026-12-09");
        let rows: Vec<(String, String)> = out["tasks"].as_array().unwrap().iter().map(|t| (t["content"].as_str().unwrap().to_string(), t["section"].as_str().unwrap().to_string())).collect();
        assert_eq!(rows, [("high".into(), "Tomorrow".into()), ("low".into(), "Tomorrow".into()), ("later".into(), "Sun, Dec 13".into())]);
    }

    #[test]
    fn todoist_now_filter_keeps_its_sections_in_order() {
        let parts = filter_sections(NOW_QUERY);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts.iter().map(|p| section_name(p)).collect::<Vec<_>>(), ["Due now", "Started, due later", "Undated"]);
        assert_eq!(filter_sections("(a, b) | c"), ["(a, b) | c"]);
        let due = json!({ "results": [
            { "id": "1", "content": "low", "priority": 1, "due": { "date": "2026-12-09" } },
            { "id": "2", "content": "p1", "priority": 4, "due": { "date": "2026-12-09T15:00:00" } }
        ]});
        let started = json!({ "results": [
            { "id": "3", "content": "essay", "priority": 2, "due": { "date": "2026-12-08" }, "deadline": { "date": "2026-12-12" } },
            { "id": "5", "content": "memo", "priority": 2, "due": { "date": "2026-12-09" }, "deadline": { "date": "2026-12-10" } },
            { "id": "2", "content": "p1 again", "priority": 4 }
        ]});
        let undated = json!({ "results": [{ "id": "4", "content": "someday", "priority": 4 }] });
        let out = parse_todoist_sections(
            &[("Due now".into(), due), ("Started, due later".into(), started), ("Undated".into(), undated)],
            "2026-12-09",
        );
        let order: Vec<&str> = out["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
        // Started, due later: same priority, the nearer deadline first even though it started later.
        assert_eq!(order, ["2", "1", "5", "3", "4"]);
        assert_eq!(out["total"], 5);
        assert_eq!(out["tasks"][3]["section"], "Started, due later");
        assert_eq!(out["tasks"][3]["deadline"], "2026-12-12");
        assert_eq!(out["tasks"][3]["overdue"], false);
        assert_eq!(out["overdue"], 0);
        assert!(looks_like_name("Now") && !looks_like_name("today | overdue"));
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
    fn ntfy_merge_dedupes_drops_old_and_never_leaks_topics() {
        let m = |id: &str, t: i64| json!({ "id": id, "time": t });
        let out = merge_ntfy(vec![m("a", 100), m("b", 50)], vec![m("a", 100), m("c", 200)], 60);
        let ids: Vec<&str> = out.iter().map(|x| x["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["c", "a"]);
        let parsed = parse_ntfy(r#"{"id":"1","event":"message","time":1,"topic":"secret-topic","message":"m"}"#);
        assert!(!parsed.to_string().contains("secret-topic"));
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
        assert!(!url_allowed("http://localhost.example/x"));
        assert!(!url_allowed("http://127.0.0.1.nip.io/"));
        assert!(url_allowed("http://127.0.0.1:9000/feed"));
        assert!(!url_allowed("https://"));
        assert!(!url_allowed("file:///c:/"));
    }
}
