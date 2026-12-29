//! Google Calendar for the clock flyout's schedule (Richard, 2026-12-10: « the clock widget to be able to show my
//! schedule … connects to the google calendar api and im able to turn on and off select calendars »).
//!
//! Sign-in is Google's installed-app flow: a « Desktop app » OAuth client that Richard creates in his own Google
//! Cloud project (client ID and secret pasted in Settings › Calendar), the browser consent page, a one-shot loopback
//! listener on 127.0.0.1 for the redirect, PKCE (S256), scope `calendar.readonly`. Only the refresh token is kept,
//! DPAPI-encrypted in the secrets store; access tokens live in memory. No password ever passes through Herzbar.
//!
//! Which calendars show is filtered here, not in the UI, so the bar's timeline and the session glow see the same
//! events as the flyout. A calendar's default is Google's own « shown in the list » flag; a toggle in Herzbar stores
//! an override per calendar id.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use reqwest::Url;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::api_poller::{CLIENT, R};
use crate::storage::db::Db;
use crate::storage::secrets;

pub const CLIENT_ID: &str = "google_client_id";
pub const CLIENT_SECRET: &str = "google_client_secret";
pub const REFRESH_TOKEN: &str = "google_refresh_token";
/// Set when Google ends the sign-in, cleared when he signs in or out himself.
const EXPIRED_KEY: &str = "google_calendar_expired";
const EXPIRED: &str = "Google sign-in expired: sign in again in Settings › Calendar";
const SCOPE: &str = "https://www.googleapis.com/auth/calendar.readonly";
const SHOWN_KEY: &str = "google_calendars_shown";
const LOGIN_WAIT: Duration = Duration::from_secs(300);

/// (access token, expiry). Dropped on sign-out.
static TOKEN: Lazy<Mutex<Option<(String, Instant)>>> = Lazy::new(|| Mutex::new(None));

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleCalendar {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub primary: bool,
    pub shown: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleStatus {
    pub has_client: bool,
    pub signed_in: bool,
}

pub fn status(db: &Db) -> GoogleStatus {
    GoogleStatus {
        has_client: secrets::get(db, CLIENT_ID).is_some() && secrets::get(db, CLIENT_SECRET).is_some(),
        signed_in: secrets::get(db, REFRESH_TOKEN).is_some(),
    }
}

/// Pure: the PKCE S256 challenge for a verifier (RFC 7636 §4.2).
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
        let _ = BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    // Never left all zero, even if the RNG call failed.
    let salt = Sha256::digest(format!("{:?}{}", Instant::now(), std::process::id()));
    for (b, s) in bytes.iter_mut().zip(salt.iter()) {
        *b ^= s;
    }
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Pure: the consent page URL.
pub fn auth_url(client_id: &str, redirect: &str, challenge: &str, state: &str) -> String {
    Url::parse_with_params(
        "https://accounts.google.com/o/oauth2/v2/auth",
        &[
            ("client_id", client_id),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("state", state),
            ("access_type", "offline"),
            // Account picker first: the client lives in Richard's personal project, he signs in with his Penn account.
            ("prompt", "select_account consent"),
        ],
    )
    .map(String::from)
    .unwrap_or_default()
}

/// Pure: the code from the redirect's request line (`GET /?state=…&code=… HTTP/1.1`), checking the state.
pub fn parse_callback(request_line: &str, state: &str) -> Result<String, String> {
    let target = request_line.split_whitespace().nth(1).ok_or("Google sent an unreadable answer")?;
    let url = Url::parse(&format!("http://127.0.0.1{target}")).map_err(|e| e.to_string())?;
    let get = |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.into_owned());
    if let Some(err) = get("error") {
        return Err(match err.as_str() {
            "access_denied" => "Sign-in was cancelled, or your organization blocked this app for Calendar".into(),
            "admin_policy_enforced" | "org_internal" => "Access blocked by your organization (its Google Workspace admin does not allow this app)".into(),
            _ => format!("Google refused the sign-in ({err})"),
        });
    }
    if get("state").as_deref() != Some(state) {
        return Err("The sign-in answer did not match this request".into());
    }
    get("code").ok_or_else(|| "Google's answer had no code".into())
}

/// Waits (off the async runtime) for the browser's redirect, answers it with a short page, returns the request line.
fn wait_for_redirect(listener: std::net::TcpListener) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + LOGIN_WAIT;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = vec![0u8; 8192];
                let mut len = 0;
                while len < buf.len() {
                    match stream.read(&mut buf[len..]) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            len += n;
                            if buf[..len].windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf[..len]).into_owned();
                let line = text.lines().next().unwrap_or("").to_string();
                // Browsers also ask for /favicon.ico: answer and keep waiting for the real redirect.
                if !line.contains("code=") && !line.contains("error=") {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let body = "<!doctype html><meta charset=utf-8><title>Herzbar</title><body style=\"font:15px system-ui;background:#202020;color:#eee;display:grid;place-items:center;height:90vh\"><div>Herzbar has your answer. You can close this tab.</div>";
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                return Ok(line);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err("Sign-in timed out (5 minutes)".into());
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn remember(token: &Value) -> Option<String> {
    let access = token["access_token"].as_str()?.to_string();
    let secs = token["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
    *TOKEN.lock() = Some((access.clone(), Instant::now() + Duration::from_secs(secs)));
    Some(access)
}

/// The Daily Dashboard's desktop client (Richard, 2026-12-10: « check how daily dashboard does it »): a « Desktop
/// app » client in his personal Google Cloud project that his Penn account signs in to. Herzbar reuses that client
/// and gets its own refresh token; the dashboard's session file is never read.
pub fn dashboard_client_file() -> Option<std::path::PathBuf> {
    let p = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("pi-dashboard-desktop").join("config").join("google-client.json");
    p.is_file().then_some(p)
}

/// Pure: client ID and secret from Google's « Download JSON » (`installed` or `web`).
pub fn parse_client_json(text: &str) -> Result<(String, String), String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "That file is not a Google OAuth client (JSON)".to_string())?;
    let c = v.get("installed").or_else(|| v.get("web")).ok_or("That file has no « installed » or « web » client")?;
    let id = c["client_id"].as_str().filter(|s| s.ends_with(".apps.googleusercontent.com")).ok_or("The client file has no client_id")?;
    let secret = c["client_secret"].as_str().filter(|s| !s.is_empty()).ok_or("The client file has no client_secret")?;
    Ok((id.to_string(), secret.to_string()))
}

/// Stores the client from a client JSON file (default: the Daily Dashboard's). Never logs or returns the secret.
pub fn import_client(db: &Db, path: Option<&str>) -> R<()> {
    let path = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => std::path::PathBuf::from(p.trim_matches('"')),
        None => dashboard_client_file().ok_or("The Daily Dashboard's client file was not found")?,
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let (id, secret) = parse_client_json(&text)?;
    secrets::set(db, CLIENT_ID, &id)?;
    secrets::set(db, CLIENT_SECRET, &secret)?;
    // A new client invalidates a token issued to the old one.
    if secrets::get(db, REFRESH_TOKEN).is_some() {
        logout(db)?;
    }
    Ok(())
}

/// The whole sign-in: consent in the browser, code for tokens, refresh token stored.
pub async fn login(db: &Db) -> R<()> {
    let id = secrets::get(db, CLIENT_ID).ok_or("Paste the OAuth client ID first")?;
    let secret = secrets::get(db, CLIENT_SECRET).ok_or("Paste the OAuth client secret first")?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr().map_err(|e| e.to_string())?.port());
    let verifier = random_token();
    let state = random_token();
    crate::win32::apps_enum::shell_open(&auth_url(&id, &redirect, &challenge(&verifier), &state), None)?;
    let line = tokio::task::spawn_blocking(move || wait_for_redirect(listener)).await.map_err(|e| e.to_string())??;
    let code = parse_callback(&line, &state)?;
    let token: Value = CLIENT
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("client_id", id.as_str()),
            ("client_secret", secret.as_str()),
            ("code", code.as_str()),
            ("code_verifier", verifier.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let refresh = token["refresh_token"].as_str().ok_or_else(|| google_error(&token, "Google did not return a sign-in token"))?;
    secrets::set(db, REFRESH_TOKEN, refresh)?;
    let _ = db.kv_set(EXPIRED_KEY, "0");
    remember(&token);
    Ok(())
}

pub fn logout(db: &Db) -> R<()> {
    *TOKEN.lock() = None;
    let _ = db.kv_set(EXPIRED_KEY, "0");
    secrets::set(db, REFRESH_TOKEN, "")
}

fn google_error(v: &Value, fallback: &str) -> String {
    v["error_description"]
        .as_str()
        .or_else(|| v["error"]["message"].as_str())
        .or_else(|| v["error"].as_str())
        .map(|m| format!("Google: {m}"))
        .unwrap_or_else(|| fallback.to_string())
}

/// A valid access token, refreshed when needed; None when not signed in.
async fn access_token(db: &Db) -> R<Option<String>> {
    if let Some((token, until)) = TOKEN.lock().clone() {
        if Instant::now() < until {
            return Ok(Some(token));
        }
    }
    let Some(refresh) = secrets::get(db, REFRESH_TOKEN) else {
        // Signed out by Google, not by him: say so at every look instead of an empty calendar (build 251).
        return if db.kv_get(EXPIRED_KEY).as_deref() == Some("1") { Err(EXPIRED.into()) } else { Ok(None) };
    };
    let id = secrets::get(db, CLIENT_ID).ok_or("The OAuth client ID is missing")?;
    let secret = secrets::get(db, CLIENT_SECRET).ok_or("The OAuth client secret is missing")?;
    let v: Value = CLIENT
        .post("https://oauth2.googleapis.com/token")
        .form(&[("client_id", id.as_str()), ("client_secret", secret.as_str()), ("refresh_token", refresh.as_str()), ("grant_type", "refresh_token")])
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    if v["error"].as_str() == Some("invalid_grant") {
        // Revoked, or a « Testing » consent screen's 7-day token expired: sign in again.
        let _ = logout(db);
        let _ = db.kv_set(EXPIRED_KEY, "1");
        return Err(EXPIRED.into());
    }
    remember(&v).map(Some).ok_or_else(|| google_error(&v, "Google refused the token refresh"))
}

async fn get(token: &str, url: Url) -> R<Value> {
    let res = CLIENT.get(url).bearer_auth(token).send().await.map_err(|e| e.to_string())?;
    let ok = res.status().is_success();
    let v: Value = res.json().await.map_err(|e| e.to_string())?;
    if ok { Ok(v) } else { Err(google_error(&v, "Google Calendar refused the request")) }
}

fn overrides(db: &Db) -> serde_json::Map<String, Value> {
    db.kv_get(SHOWN_KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn set_shown(db: &Db, id: &str, shown: bool) -> R<()> {
    let mut map = overrides(db);
    map.insert(id.to_string(), Value::Bool(shown));
    db.kv_set(SHOWN_KEY, &Value::Object(map).to_string()).map_err(|e| e.to_string())
}

/// Pure: calendarList items to the panel's list, with the stored overrides applied.
pub fn parse_calendars(list: &Value, overrides: &serde_json::Map<String, Value>) -> Vec<GoogleCalendar> {
    let mut out: Vec<GoogleCalendar> = list["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|c| {
                    let id = c["id"].as_str()?.to_string();
                    let primary = c["primary"].as_bool().unwrap_or(false);
                    let default = c["selected"].as_bool().unwrap_or(primary);
                    Some(GoogleCalendar {
                        name: c["summaryOverride"].as_str().or_else(|| c["summary"].as_str()).unwrap_or(&id).to_string(),
                        color: c["backgroundColor"].as_str().map(String::from),
                        primary,
                        shown: overrides.get(&id).and_then(Value::as_bool).unwrap_or(default),
                        id,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.primary.cmp(&a.primary).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

pub async fn calendars(db: &Db) -> R<Vec<GoogleCalendar>> {
    let token = access_token(db).await?.ok_or("Not signed in to Google")?;
    let url = Url::parse_with_params("https://www.googleapis.com/calendar/v3/users/me/calendarList", &[("maxResults", "250")]).map_err(|e| e.to_string())?;
    Ok(parse_calendars(&get(&token, url).await?, &overrides(db)))
}

fn local_midnight(date: &str) -> Option<String> {
    let d = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    Local.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest().map(|t| t.to_rfc3339())
}

fn when(v: &Value) -> Option<(String, bool)> {
    if let Some(t) = v["dateTime"].as_str() {
        return DateTime::parse_from_rfc3339(t).ok().map(|t| (t.with_timezone(&Utc).to_rfc3339(), false));
    }
    local_midnight(v["date"].as_str()?).map(|t| (t, true))
}

/// Pure: an events.list answer to the feed's event objects (same shape as the ICS ones, plus color, join link,
/// calendar id). Cancelled events and ones Richard declined are left out.
pub fn parse_events(list: &Value, cal: &GoogleCalendar) -> Vec<Value> {
    let Some(items) = list["items"].as_array() else { return Vec::new() };
    items
        .iter()
        .filter(|e| e["status"].as_str() != Some("cancelled"))
        .filter(|e| {
            !e["attendees"].as_array().is_some_and(|a| a.iter().any(|p| p["self"].as_bool() == Some(true) && p["responseStatus"].as_str() == Some("declined")))
        })
        .filter_map(|e| {
            let (start, all_day) = when(&e["start"])?;
            let (end, _) = when(&e["end"]).unwrap_or((start.clone(), all_day));
            let join = e["hangoutLink"].as_str().map(String::from).or_else(|| {
                e["conferenceData"]["entryPoints"].as_array()?.iter().find(|p| p["entryPointType"].as_str() == Some("video"))?["uri"].as_str().map(String::from)
            });
            let guests = e["attendees"].as_array().map(Vec::as_slice).unwrap_or_default();
            let me = |p: &&Value| p["self"].as_bool() == Some(true);
            Some(json!({
                "uid": format!("g:{}", e["id"].as_str().unwrap_or("")),
                "title": e["summary"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("(No title)"),
                "start": start,
                "end": end,
                "allDay": all_day,
                "location": e["location"].as_str(),
                "url": e["htmlLink"].as_str(),
                "join": join,
                "calendar": cal.name,
                "calendarId": cal.id,
                "color": e["backgroundColor"].as_str().or(cal.color.as_deref()),
                "recurring": e["recurringEventId"].is_string(),
                "free": e["transparency"].as_str() == Some("transparent"),
                "withOthers": guests.iter().any(|p| !me(&p) && p["resource"].as_bool() != Some(true)),
                "unanswered": guests.iter().find(me).is_some_and(|p| p["responseStatus"].as_str() == Some("needsAction")),
                "source": "google",
            }))
        })
        .collect()
}

/// Events from yesterday to 8 days ahead on the shown calendars; None when not signed in.
pub async fn events(db: &Db) -> R<Option<Vec<Value>>> {
    let Some(token) = access_token(db).await? else { return Ok(None) };
    let list = get(&token, Url::parse_with_params("https://www.googleapis.com/calendar/v3/users/me/calendarList", &[("maxResults", "250")]).map_err(|e| e.to_string())?).await?;
    let from = (Utc::now() - chrono::Duration::days(1)).to_rfc3339();
    let to = (Utc::now() + chrono::Duration::days(8)).to_rfc3339();
    let mut out = Vec::new();
    for cal in parse_calendars(&list, &overrides(db)).into_iter().filter(|c| c.shown) {
        let mut url = Url::parse("https://www.googleapis.com/calendar/v3/calendars").map_err(|e| e.to_string())?;
        url.path_segments_mut().map_err(|_| "bad URL")?.push(&cal.id).push("events");
        url.query_pairs_mut()
            .append_pair("timeMin", &from)
            .append_pair("timeMax", &to)
            .append_pair("singleEvents", "true")
            .append_pair("orderBy", "startTime")
            .append_pair("maxResults", "250");
        out.extend(parse_events(&get(&token, url).await?, &cal));
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256() {
        // Expected from Python's hashlib + urlsafe_b64encode, unpadded (RFC 7636 §4.2).
        assert_eq!(challenge("lucent-pkce-test-verifier"), "9qDy1v8b3UjG3bJ8SRgmDbMrzdt9U2E0Gf9Eb5mRYpM");
    }

    #[test]
    fn client_json() {
        let f = r#"{"installed":{"client_id":"123-abc.apps.googleusercontent.com","project_id":"p","auth_uri":"https://accounts.google.com/o/oauth2/auth","client_secret":"GOCSPX-x","redirect_uris":["http://localhost"]}}"#;
        assert_eq!(parse_client_json(f).unwrap(), ("123-abc.apps.googleusercontent.com".into(), "GOCSPX-x".into()));
        assert!(parse_client_json(r#"{"web":{"client_id":"x"}}"#).is_err());
        assert!(parse_client_json("nope").is_err());
    }

    #[test]
    fn callback() {
        assert_eq!(parse_callback("GET /?state=abc&code=4%2F0Ab&scope=x HTTP/1.1", "abc").unwrap(), "4/0Ab");
        assert!(parse_callback("GET /?state=zzz&code=1 HTTP/1.1", "abc").is_err());
        assert!(parse_callback("GET /?error=access_denied&state=abc HTTP/1.1", "abc").unwrap_err().starts_with("Sign-in was cancelled"));
        assert!(parse_callback("GET /?error=admin_policy_enforced&state=abc HTTP/1.1", "abc").unwrap_err().starts_with("Access blocked by your organization"));
    }

    #[test]
    fn calendars_and_events() {
        let list = json!({"items": [
            {"id": "b@group", "summary": "Bravo", "backgroundColor": "#123456", "selected": false},
            {"id": "me@x", "summary": "me@x", "summaryOverride": "Mine", "primary": true, "selected": true},
            {"id": "a@group", "summary": "alpha", "selected": true}
        ]});
        let mut o = serde_json::Map::new();
        o.insert("a@group".into(), Value::Bool(false));
        let cals = parse_calendars(&list, &o);
        assert_eq!(cals.iter().map(|c| (c.name.as_str(), c.shown)).collect::<Vec<_>>(), [("Mine", true), ("alpha", false), ("Bravo", false)]);
        let ev = json!({"items": [
            {"id": "1", "summary": "Standup", "start": {"dateTime": "2026-12-10T09:00:00-05:00"}, "end": {"dateTime": "2026-12-10T09:15:00-05:00"}, "hangoutLink": "https://meet.google.com/x"},
            {"id": "2", "status": "cancelled", "start": {"date": "2026-12-10"}},
            {"id": "3", "summary": "Trip", "start": {"date": "2026-12-11"}, "end": {"date": "2026-12-12"}, "recurringEventId": "r"},
            {"id": "4", "summary": "Nope", "start": {"dateTime": "2026-12-10T10:00:00Z"}, "end": {"dateTime": "2026-12-10T11:00:00Z"}, "attendees": [{"self": true, "responseStatus": "declined"}]}
        ]});
        let out = parse_events(&ev, &cals[0]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["start"], "2026-12-10T14:00:00+00:00");
        assert_eq!(out[0]["join"], "https://meet.google.com/x");
        assert_eq!(out[1]["allDay"], true);
        assert_eq!(out[1]["recurring"], true);
        assert_eq!(out[0]["calendar"], "Mine");
        let ev = json!({"items": [
            {"id": "5", "start": {"dateTime": "2026-12-10T10:00:00Z"}, "attendees": [{"self": true, "responseStatus": "needsAction"}, {"email": "a@x"}]},
            {"id": "6", "start": {"dateTime": "2026-12-10T10:00:00Z"}, "attendees": [{"self": true, "responseStatus": "accepted"}, {"email": "room@x", "resource": true}]},
            {"id": "7", "start": {"dateTime": "2026-12-10T10:00:00Z"}}
        ]});
        let flags: Vec<_> = parse_events(&ev, &cals[0]).iter().map(|e| (e["withOthers"] == true, e["unanswered"] == true)).collect();
        assert_eq!(flags, [(true, true), (false, false), (false, false)]);
    }
}
