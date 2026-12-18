//! A tiny HTTP server that serves the reader UI and its JSON API.
//!
//! Only what a reader needs: listing messages, opening one, fetching a message
//! body or attachment, searching and remembering what has been read.  Nothing
//! here can change the mbox file.

use crate::index;
use crate::mail;
use crate::mboxscan::Scanner;
use rusqlite::{params, Connection};
use serde_json::json;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

pub struct State {
    /// Path of the mbox being read.
    pub conn: Mutex<Connection>,
    pub mbox: PathBuf,
    pub mbox_file: Mutex<File>,
    pub name: String,
    pub owner: String,
}

const PAGE_SIZE: i64 = 40;

pub fn start(state: Arc<State>, port: u16) -> std::io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let actual = listener.local_addr()?.port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            if let Ok(stream) = stream {
                let st = state.clone();
                thread::spawn(move || {
                    let _ = handle(stream, st);
                });
            }
        }
    });
    Ok(actual)
}

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    body: Vec<u8>,
}

pub fn handle(mut stream: TcpStream, state: Arc<State>) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(8192);
    let mut tmp = [0u8; 8192];
    // Read headers.
    let head_end = loop {
        let n = match stream.read(&mut tmp) {
            Ok(0) => break None,
            Ok(n) => n,
            Err(_) => break None,
        };
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break Some(pos + 4);
        }
        if buf.len() > 1 << 20 {
            break None;
        }
    };
    let Some(head_end) = head_end else {
        return Ok(());
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let Some(request_line) = lines.next() else {
        return Ok(());
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body: Vec<u8> = buf[head_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }

    let (raw_path, qs) = match target.split_once('?') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (target.clone(), String::new()),
    };
    let mut query = HashMap::new();
    for pair in qs.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        query.insert(percent_decode(k), percent_decode(v));
    }

    let req = Request {
        method,
        path: if raw_path.is_empty() { "/".into() } else { raw_path },
        query,
        body,
    };
    let (status, ctype, bytes) = std::panic::catch_unwind(|| route(&req, &state))
        .unwrap_or_else(|_| {
            let msg = json!({"error": "internal error"}).to_string();
            (500, "application/json".to_string(), msg.into_bytes())
        });
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let mut out = Vec::with_capacity(bytes.len() + 256);
    out.extend_from_slice(
        format!("HTTP/1.1 {} {}\r\n", status, reason).as_bytes(),
    );
    out.extend_from_slice(format!("Content-Type: {}\r\n", ctype).as_bytes());
    out.extend_from_slice(format!("Content-Length: {}\r\n", bytes.len()).as_bytes());
    out.extend_from_slice(b"Cache-Control: no-store\r\n");
    out.extend_from_slice(b"X-Content-Type-Options: nosniff\r\n");
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(&bytes);
    let _ = stream.write_all(&out);
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
    Ok(())
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

fn percent_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16);
            let lo = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h << 4 | l) as u8);
                i += 3;
                continue;
            }
        } else if b[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn route(req: &Request, state: &Arc<State>) -> (u16, String, Vec<u8>) {
    let path = req.path.as_str();
    if path == "/" || path == "/index.html" {
        return (200, "text/html; charset=utf-8".to_string(), include_str!("web/index.html").as_bytes().to_vec());
    }
    if path == "/app.css" {
        return (200, "text/css; charset=utf-8".to_string(), include_str!("web/app.css").as_bytes().to_vec());
    }
    if path == "/app.js" {
        return (200, "application/javascript; charset=utf-8".to_string(), include_str!("web/app.js").as_bytes().to_vec());
    }
    if path.starts_with("/font/") {
        if let Some(b) = font_bytes(path) {
            return (200, "font/woff2".to_string(), b);
        }
        return (404, "text/plain".to_string(), b"not found".to_vec());
    }
    if path == "/api/state" {
        return api_state(state);
    }
    if path == "/api/labels" {
        let sort = req.query.get("sort").map(|s| s.as_str()).unwrap_or("count");
        let conn = state.conn.lock().unwrap();
        let v = labels_list(&conn, sort);
        return (200, "application/json".to_string(), v.to_string().into_bytes());
    }
    if path == "/api/list" {
        return api_list(req, state);
    }
    if path.starts_with("/api/thread/") {
        let id = percent_decode(&path["/api/thread/".len()..]);
        return api_thread(&id, state);
    }
    if path.starts_with("/api/message/") && path.ends_with("/body") {
        let mid = percent_decode(&path["/api/message/".len()..path.len() - "/body".len()]);
        let format = req.query.get("format").map(|s| s.as_str()).unwrap_or("html");
        return api_body(&mid, format, state);
    }
    if path.starts_with("/api/message/") && path.contains("/attachment/") {
        let rest = &path["/api/message/".len()..];
        let mut it = rest.split("/attachment/");
        let mid = percent_decode(it.next().unwrap_or(""));
        let idx: usize = it.next().unwrap_or("0").parse().unwrap_or(0);
        return api_attachment(&mid, idx, state);
    }
    if path == "/api/read" && req.method == "POST" {
        let v: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
        if let Some(ids) = v.get("ids").and_then(|v| v.as_array()) {
            let nums: Vec<i64> = ids.iter().filter_map(|v| v.as_i64()).collect();
            if let Ok(conn) = state.conn.lock() {
                let _ = index::mark_read(&conn, &nums);
            }
        }
        return (204, "application/json".to_string(), b"".to_vec());
    }
    (404, "text/plain".to_string(), format!("no route {path}").into_bytes())
}

fn api_state(state: &Arc<State>) -> (u16, String, Vec<u8>) {
    let conn = state.conn.lock().unwrap();
    let counts = folder_counts(&conn);
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap_or(0);
    let unread: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages m WHERE m.labels LIKE '%,inbox,%'
             AND NOT EXISTS (SELECT 1 FROM read_state r WHERE r.msg_id=m.id)",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let owner = state.owner.clone();
    let indexed_at = index::get_meta(&conn, "indexed_at").unwrap_or_default();
    let max_message = index::get_meta(&conn, "max_message").unwrap_or_default();
    let v = json!({
        "name": state.name,
        "mbox": state.mbox.display().to_string(),
        "owner": owner,
        "total": total,
        "unread": unread,
        "indexed_at": indexed_at,
        "max_message": max_message,
        "counts": counts,
    });
    (200, "application/json".to_string(), v.to_string().into_bytes())
}

pub const FOLDERS: [&str; 7] = ["inbox", "starred", "important", "sent", "drafts", "spam", "trash"];

/// True when the mailbox carries label information (Gmail exports do).  Without
/// labels the Inbox falls back to "everything not filed away somewhere else".
fn has_labels(conn: &Connection) -> bool {
    conn.query_row("SELECT COUNT(*) FROM messages WHERE labels <> ''", [], |r| r.get::<_, i64>(0))
        .map(|n| n > 0)
        .unwrap_or(false)
}

/// SQL condition for a folder, given whether labels are available.
fn folder_sql(folder: &str, labelled: bool) -> Option<String> {
    match folder {
        "" | "all" => None,
        "inbox" => {
            if labelled {
                Some("m.labels LIKE '%,inbox,%'".to_string())
            } else {
                // No labels in this mbox: treat anything that is not clearly
                // filed as inbox mail.
                Some(
                    "(m.labels NOT LIKE '%,spam,%' AND m.labels NOT LIKE '%,trash,%'\n                     AND m.labels NOT LIKE '%,draft,%' AND m.labels NOT LIKE '%,sent,%')"
                        .to_string(),
                )
            }
        }
        f if FOLDERS.contains(&f) => Some(format!("m.labels LIKE '%,{f},%'")),
        _ => None,
    }
}

/// Labels that Gmail/the mailbox manage itself; they are not browsable
/// "labels" the way the user's own labels are.
const SYSTEM_LABELS: [&str; 14] = [
    "inbox", "important", "starred", "sent", "drafts", "spam", "trash", "unread",
    "opened", "not read", "archived", "imap_nonjunk", "imap_junk", "chat",
];

/// Every label present in the mbox, with the number of messages carrying it.
fn labels_list(conn: &Connection, sort: &str) -> serde_json::Value {
    let mut counts: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    if let Ok(mut st) = conn.prepare("SELECT labels FROM messages") {
        if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) {
            for l in rows.flatten() {
                for part in l.split(',') {
                    let t = part.trim();
                    if t.is_empty() || SYSTEM_LABELS.contains(&t) {
                        continue;
                    }
                    *counts.entry(t.to_string()).or_insert(0) += 1;
                }
            }
        }
    }
    let mut v: Vec<(String, i64)> = counts.into_iter().collect();
    if sort == "name" {
        v.sort_by(|a, b| a.0.cmp(&b.0));
    } else {
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    }
    v.truncate(80);
    json!({ "labels": v.iter().map(|(n, c)| json!({ "label": n, "count": c })).collect::<Vec<_>>(),
            "sort": sort })
}

fn folder_counts(conn: &Connection) -> serde_json::Value {
    let labelled = has_labels(conn);
    let mut out = serde_json::Map::new();
    for f in FOLDERS {
        let n: i64 = match folder_sql(f, labelled) {
            Some(cond) => conn
                .query_row(&format!("SELECT COUNT(*) FROM messages m WHERE {cond}"), [], |r| r.get(0))
                .unwrap_or(0),
            None => conn
                .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
                .unwrap_or(0),
        };
        out.insert(f.to_string(), json!(n));
    }
    serde_json::Value::Object(out)
}


/// Split a query into tokens.  Quoted text stays together (and keeps its
/// quotes) so that `label:"Category Personal"` and `"gift card"` survive.


/// Escape a user term for use inside an FTS5 MATCH expression.

/// SQLite placeholders are positional across the whole statement, so each
/// condition's `?1..?k` has to be shifted to the current parameter index.

fn api_list(req: &Request, state: &Arc<State>) -> (u16, String, Vec<u8>) {
    let folder = req.query.get("folder").cloned().unwrap_or_default();
    let q = req.query.get("q").cloned().unwrap_or_default();
    let offset: i64 = req.query.get("offset").and_then(|v| v.parse().ok()).unwrap_or(0).max(0);
    let limit: i64 = req.query.get("limit").and_then(|v| v.parse().ok()).unwrap_or(PAGE_SIZE).clamp(1, 200);

    let conn = state.conn.lock().unwrap();
    // ---- search query -> one boolean SQL expression ----
    let plan = crate::query::plan(&q, &state.owner);
    let mut where_parts: Vec<String> = vec!["m.thrid <> ''".to_string()];
    let mut vals: Vec<rusqlite::types::Value> = Vec::new();
    if !plan.sql.is_empty() {
        where_parts.push(format!("({})", plan.sql));
        for a in &plan.args {
            match a.parse::<i64>() {
                Ok(n) => vals.push(rusqlite::types::Value::Integer(n)),
                Err(_) => vals.push(rusqlite::types::Value::Text(a.clone())),
            }
        }
    }
    if let Some(cond) = folder_sql(&folder, has_labels(&conn)) {
        where_parts.push(format!("({cond})"));
    }
    let where_sql = where_parts.join(" AND ");
    if std::env::var("GMBOX_SQL").is_ok() {
        eprintln!("SQL: {where_sql}\nVALS: {vals:?}");
    }
    let count_sql = format!(
        "SELECT COUNT(*) FROM (SELECT m.thrid FROM messages m WHERE {where_sql} GROUP BY m.thrid)"
    );
    let total: i64 = match conn.prepare(&count_sql) {
        Ok(mut st) => st
            .query_map(rusqlite::params_from_iter(vals.iter()), |r| r.get::<_, i64>(0))
            .ok()
            .and_then(|mut it| it.next())
            .and_then(|r| r.ok())
            .unwrap_or(0),
        Err(e) => {
            return (500, "application/json".into(), json!({"error": e.to_string()}).to_string().into_bytes())
        }
    };

    // Ordering: the requested column, always with a stable date tiebreaker.
    let sort = req.query.get("sort").map(|s| s.as_str()).unwrap_or("date");
    let asc = req.query.get("dir").map(|d| d == "asc").unwrap_or(false);
    let dir_sql = if asc { "ASC" } else { "DESC" };
    let order = match sort {
        // blanks sort last in both directions, like Gmail
        "sender" => format!(
            "CASE WHEN g.last_name = '' AND g.last_email = '' THEN 1 ELSE 0 END, \
             lower(g.last_name) {dir_sql}, lower(g.last_email) {dir_sql}"),
        "subject" => format!(
            "CASE WHEN g.subject = '' THEN 1 ELSE 0 END, lower(g.subject) {dir_sql}"),
        "attachments" => format!("g.atts {dir_sql}"),
        "messages" => format!("g.n {dir_sql}"),
        "unread" => format!("g.unread {dir_sql}"),
        "size" => format!("g.size {dir_sql}"),
        _ => format!("CASE WHEN g.last_ts = 0 THEN 1 ELSE 0 END, g.last_ts {dir_sql}"),
    };
    let tiebreak = if sort == "date" {
        String::new()
    } else {
        ", g.last_ts DESC".to_string()
    };

    let list_sql = format!(
        "SELECT g.thrid, g.last_ts, g.n, g.subject, g.last_name, g.last_email,
                g.snippet, g.inbox_n, g.atts, g.unread, g.starred, g.important
         FROM (
            SELECT m.thrid AS thrid,
                   MAX(m.date_ts) AS last_ts,
                   COUNT(*) AS n,
                   COALESCE((SELECT m2.subject FROM messages m2 WHERE m2.thrid = m.thrid AND m2.subject <> '' ORDER BY m2.date_ts DESC, m2.id DESC LIMIT 1), '') AS subject,
                   (SELECT m2.from_name FROM messages m2 WHERE m2.thrid = m.thrid ORDER BY m2.date_ts DESC, m2.id DESC LIMIT 1) AS last_name,
                   (SELECT m2.from_email FROM messages m2 WHERE m2.thrid = m.thrid ORDER BY m2.date_ts DESC, m2.id DESC LIMIT 1) AS last_email,
                   (SELECT m2.snippet FROM messages m2 WHERE m2.thrid = m.thrid ORDER BY m2.date_ts DESC, m2.id DESC LIMIT 1) AS snippet,
                   (SELECT COUNT(*) FROM messages m3 WHERE m3.thrid = m.thrid AND m3.labels LIKE '%,inbox,%') AS inbox_n,
                   (SELECT COALESCE(SUM(m3.att_count),0) FROM messages m3 WHERE m3.thrid = m.thrid) AS atts,
                   (SELECT SUM(CASE WHEN EXISTS(SELECT 1 FROM read_state r WHERE r.msg_id = m4.id) THEN 0 ELSE 1 END)
                      FROM messages m4 WHERE m4.thrid = m.thrid) AS unread,
                   MAX(CASE WHEN m.labels LIKE '%,starred,%' THEN 1 ELSE 0 END) AS starred,
                   MAX(CASE WHEN m.labels LIKE '%,important,%' THEN 1 ELSE 0 END) AS important,
                   COALESCE(SUM(m.size),0) AS size
            FROM messages m
            WHERE {where_sql}
            GROUP BY m.thrid
         ) g
         ORDER BY {order}{tiebreak}
         LIMIT ? OFFSET ?"
    );


    let mut vals2 = vals.clone();
    vals2.push(rusqlite::types::Value::Integer(limit));
    vals2.push(rusqlite::types::Value::Integer(offset));

    let threads = match conn.prepare(&list_sql) {
        Ok(mut st) => st
            .query_map(rusqlite::params_from_iter(vals2.iter()), |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "date": r.get::<_, i64>(1)?,
                    "count": r.get::<_, i64>(2)?,
                    "subject": r.get::<_, String>(3)?,
                    "from_name": r.get::<_, String>(4)?,
                    "from_email": r.get::<_, String>(5)?,
                    "snippet": r.get::<_, String>(6)?,
                    "inbox": r.get::<_, i64>(7)? > 0,
                    "attachments": r.get::<_, i64>(8)?,
                    "unread": r.get::<_, Option<i64>>(9)?.unwrap_or(0),
                    "starred": r.get::<_, i64>(10)? > 0,
                    "important": r.get::<_, i64>(11)? > 0,
                }))
            })
            .map(|it| it.filter_map(|r| r.ok()).collect::<Vec<_>>())
            .unwrap_or_default(),
        Err(e) => {
            return (500, "application/json".into(),
                    json!({"error": e.to_string(), "sql": list_sql}).to_string().into_bytes())
        }
    };

    let v = json!({ "threads": threads, "total": total, "query": q, "folder": folder,
                    "sort": sort, "dir": if asc { "asc" } else { "desc" } });
    (200, "application/json".into(), v.to_string().into_bytes())
}

fn api_thread(id: &str, state: &Arc<State>) -> (u16, String, Vec<u8>) {
    let conn = state.conn.lock().unwrap();
    let mut stmt = match conn.prepare(
        "SELECT id, subject, from_name, from_email, to_addr, date_ts, date_hdr,
                snippet, has_html, att_count, att_json, labels
         FROM messages WHERE thrid = ?1 ORDER BY date_ts, id",
    ) {
        Ok(s) => s,
        Err(e) => return (500, "application/json".to_string(), json!({"error": e.to_string()}).to_string().into_bytes()),
    };
    let rows = stmt
        .query_map(params![id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "subject": r.get::<_, String>(1)?,
                "from_name": r.get::<_, String>(2)?,
                "from_email": r.get::<_, String>(3)?,
                "to": r.get::<_, String>(4)?,
                "date_ts": r.get::<_, i64>(5)?,
                "date_hdr": r.get::<_, String>(6)?,
                "snippet": r.get::<_, String>(7)?,
                "has_html": r.get::<_, i32>(8)? != 0,
                "att_count": r.get::<_, i32>(9)?,
                "attachments": serde_json::from_str::<serde_json::Value>(&r.get::<_, String>(10)?).unwrap_or(json!([])),
                "labels": r.get::<_, String>(11)?,
            }))
        })
        .map(|it| it.collect::<Result<Vec<_>, _>>())
        .unwrap_or(Ok(Vec::new()))
        .unwrap_or_default();
    // The conversation title is the subject of the newest message that has
    // one, exactly like the list row, so the two always agree.
    let subject = rows
        .iter()
        .rev()
        .find_map(|r| {
            r.get("subject")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_string();
    let v = json!({ "thread": id, "subject": subject, "messages": rows });
    (200, "application/json".to_string(), v.to_string().into_bytes())
}

fn api_body(id: &str, format: &str, state: &Arc<State>) -> (u16, String, Vec<u8>) {
    let mid: i64 = match id.parse() {
        Ok(v) => v,
        Err(_) => return (400, "application/json".to_string(), json!({"error":"bad id"}).to_string().into_bytes()),
    };
    let (off, len) = {
        let conn = state.conn.lock().unwrap();
        match conn.query_row(
            "SELECT off, len FROM messages WHERE id = ?1",
            params![mid],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        ) {
            Ok(v) => (v.0 as u64, v.1 as u64),
            Err(_) => return (404, "application/json".to_string(), json!({"error":"not found"}).to_string().into_bytes()),
        }
    };
    let bytes = {
        let mut f = state.mbox_file.lock().unwrap();
        // Only the bytes of this message: len, capped for safety.
        match Scanner::read_message(&mut f, off, len, 64 * 1024 * 1024) {
            Ok(b) => b,
            Err(e) => return (500, "text/plain".to_string(), e.to_string().into_bytes()),
        }
    };
    let parsed = mail::parse_message(&bytes);
    let _ = parsed;
    // Re-parse to find the best body part.
    let mut html: Option<String> = None;
    let mut text: Option<String> = None;
    if let Ok(m) = mailparse::parse_mail(&bytes) {
        pick_body(&m, &mut html, &mut text);
    }
    match format {
        "text" => {
            let has_text = text.is_some();
            let body = text.clone().unwrap_or_else(|| html.clone().map(|h| mail::html_to_text(&h)).unwrap_or_default());
            let v = json!({ "kind": if has_text { "text" } else { "html" }, "body": body });
            (200, "application/json".to_string(), v.to_string().into_bytes())
        }
        _ => {
            let cid_map: std::collections::HashMap<String, usize> = parsed
                .attachments
                .iter()
                .enumerate()
                .filter(|(_, a)| !a.cid.is_empty())
                .map(|(i, a)| (a.cid.clone(), i))
                .collect();
            let inline_fallback: Vec<usize> = parsed
                .attachments
                .iter()
                .enumerate()
                .filter(|(_, a)| a.cid.is_empty() && a.mime.starts_with("image/"))
                .map(|(i, _)| i)
                .collect();
            let has_html_part = html.is_some();
            let raw = html.clone().unwrap_or_else(|| {
                let t = text.clone().unwrap_or_default();
                format!("<pre style=\"white-space:pre-wrap;font-family:inherit\">{}</pre>", escape_html(&t))
            });
            let rewritten = rewrite_cid(&raw, mid, &cid_map, &inline_fallback);
            let clean = mail::sanitise_html(&rewritten);
            let v = json!({ "kind": if has_html_part { "html" } else { "text" }, "body": clean });
            (200, "application/json".to_string(), v.to_string().into_bytes())
        }
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Point `cid:...` image references at the attachment endpoint.
///
/// Exact matches use the part's Content-ID.  Some Gmail exports reference
/// images by an id the MIME parts do not carry, so those references fall back
/// to the message's inline images in document order; anything left over
/// becomes a placeholder instead of a broken `cid:` URL.
fn rewrite_cid(
    html: &str,
    mid: i64,
    map: &std::collections::HashMap<String, usize>,
    inline_fallback: &[usize],
) -> String {
    if (!map.is_empty() || !inline_fallback.is_empty()) && !html.contains("cid:") {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    let mut fallback: Vec<usize> = inline_fallback.to_vec();
    while let Some(pos) = rest.find("cid:") {
        out.push_str(&rest[..pos]);
        rest = &rest[pos + 4..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c == '>' || c == ' ' || c == ')')
            .unwrap_or(rest.len());
        let cid = &rest[..end];
        match map.get(cid) {
            Some(i) => out.push_str(&format!("/api/message/{}/attachment/{}", mid, i)),
            None => match fallback.first().copied() {
                // the reference has no Content-ID twin: use the next inline image
                Some(i) => {
                    fallback.remove(0);
                    out.push_str(&format!("/api/message/{}/attachment/{}", mid, i));
                }
                None => out.push_str(
                    "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='240'                      height='60'%3E%3Crect width='240' height='60' fill='%23f1f3f4'/%3E%3Ctext                      x='12' y='36' font-family='Arial' font-size='13' fill='%235f6368'%3Eimage                      not available%3C/text%3E%3C/svg%3E",
                ),
            },
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn pick_body(
    part: &mailparse::ParsedMail<'_>,
    html: &mut Option<String>,
    text: &mut Option<String>,
) {
    let mime = part.ctype.mimetype.to_ascii_lowercase();
    if mime.starts_with("multipart/") {
        for sub in part.subparts.iter() {
            pick_body(sub, html, text);
        }
        return;
    }
    if mime == "text/html" && html.is_none() {
        if let Ok(b) = part.get_body() {
            *html = Some(b);
        }
    } else if mime == "text/plain" && text.is_none() {
        if let Ok(b) = part.get_body() {
            *text = Some(b);
        }
    }
}

fn api_attachment(mid: &str, idx: usize, state: &Arc<State>) -> (u16, String, Vec<u8>) {
    let id: i64 = match mid.parse() {
        Ok(v) => v,
        Err(_) => return (400, "text/plain".to_string(), b"bad id".to_vec()),
    };
    let (off, len, att_json) = {
        let conn = state.conn.lock().unwrap();
        match conn.query_row(
            "SELECT off, len, att_json FROM messages WHERE id = ?1",
            params![id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
        ) {
            Ok(v) => (v.0 as u64, v.1 as u64, v.2),
            Err(_) => return (404, "text/plain".to_string(), b"not found".to_vec()),
        }
    };
    let atts: Vec<serde_json::Value> = serde_json::from_str(&att_json).unwrap_or_default();
    let Some(att) = atts.get(idx) else {
        return (404, "text/plain".to_string(), b"no such attachment".to_vec());
    };
    let mime = att.get("mime").and_then(|v| v.as_str()).unwrap_or("application/octet-stream").to_string();
    let bytes = {
        let mut f = state.mbox_file.lock().unwrap();
        // Attachments are the tail of the message; scanning for the part is
        // done by re-parsing, so we just need the message bytes.
        match Scanner::read_message(&mut f, off, len, 128 * 1024 * 1024) {
            Ok(b) => b,
            Err(_) => return (500, "text/plain".to_string(), b"read error".to_vec()),
        }
    };
    if let Ok(m) = mailparse::parse_mail(&bytes) {
        let mut found: Vec<(String, Vec<u8>)> = Vec::new();
        collect_attachments(&m, &mut found);
        if let Some((_, data)) = found.get(idx) {
            return (200, mime, data.clone());
        }
    }
    (404, "text/plain".to_string(), b"attachment missing".to_vec())
}

fn collect_attachments(part: &mailparse::ParsedMail<'_>, out: &mut Vec<(String, Vec<u8>)>) {
    use mailparse::DispositionType;
    let mime = part.ctype.mimetype.to_ascii_lowercase();
    if mime.starts_with("multipart/") {
        for sub in part.subparts.iter() {
            collect_attachments(sub, out);
        }
        return;
    }
    let disp = part.get_content_disposition();
    let is_attachment = disp.disposition == DispositionType::Attachment;
    let filename = disp.params.get("filename").cloned().unwrap_or_default();
    if !is_attachment && (filename.is_empty() && (mime.starts_with("text/") || mime == "message/rfc822")) {
        return;
    }
    if let Ok(raw) = part.get_body_raw() {
        out.push((mime.clone(), raw));
    }
}

fn font_bytes(path: &str) -> Option<Vec<u8>> {
    let name = path.trim_start_matches("/font/");
    let data: &[u8] = match name {
        "roboto-400.woff2" => include_bytes!("web/fonts/roboto-400.woff2"),
        "roboto-500.woff2" => include_bytes!("web/fonts/roboto-500.woff2"),
        "roboto-700.woff2" => include_bytes!("web/fonts/roboto-700.woff2"),
        _ => return None,
    };
    Some(data.to_vec())
}


