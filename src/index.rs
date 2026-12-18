//! The search index / database.
//!
//! Everything derived from the mbox file lives here, in a SQLite database that
//! sits next to the mbox file (same name, different extension).  The mbox file
//! itself is only ever read.

use crate::mail::{self, header_block, ParsedMessage};
use crate::mboxscan::{RawMessage, Scanner};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
const MAGIC: &str = "gmbox-search-index-v3";

/// Columns the search operators need.  An index built by an older version is
/// missing some of them, and `CREATE TABLE IF NOT EXISTS` will not add them,
/// so its presence is checked before an index is reused.
const REQUIRED_COLUMNS: [&str; 24] = [
    "id", "message_id", "thrid", "subject", "from_name", "from_email", "to_addr",
    "date_ts", "date_hdr", "labels", "sender", "snippet", "body", "has_html",
    "att_count", "att_json", "off", "len", "size", "cc", "bcc", "delivered_to",
    "headers", "marks",
];

/// True when the messages table has every column the current version uses.
pub fn schema_ok(conn: &Connection) -> bool {
    let mut stmt = match conn.prepare("PRAGMA table_info(messages)") {
        Ok(s) => s,
        Err(_) => return false,
    };
    let have: Vec<String> = match stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
    {
        Ok(v) => v,
        Err(_) => return false,
    };
    REQUIRED_COLUMNS.iter().all(|c| have.iter().any(|h| h == c))
}

/// Index file for `something.mbox` -> `something.db` (same name, new
/// extension).  An existing file is reused when it is a SQLite database (an
/// index written by an older gmbox is simply rebuilt); only a file that is not
/// a database at all sends us to `something.db2`, `something.db3`, ...
pub fn db_path_for(mbox: &Path) -> PathBuf {
    let dir = mbox.parent().unwrap_or(Path::new("."));
    let stem = mbox
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "index".to_string());
    for ext in [".db", ".db2", ".db3", ".db4", ".db5"] {
        let candidate = dir.join(format!("{}{}", stem, ext));
        if !candidate.exists() || is_sqlite(&candidate) {
            return candidate;
        }
    }
    dir.join(format!("{}.db", stem))
}

/// A SQLite file starts with this magic string.
fn is_sqlite(path: &Path) -> bool {
    match std::fs::File::open(path) {
        Ok(mut f) => {
            let mut head = [0u8; 15];
            use std::io::Read;
            match f.read_exact(&mut head) {
                Ok(()) => &head == b"SQLite format 3",
                Err(_) => false,
            }
        }
        Err(_) => false,
    }
}

pub fn open_db(path: &Path, read_write: bool) -> rusqlite::Result<Connection> {
    let flags = if read_write {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
    } else {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let conn = Connection::open_with_flags(path, flags)?;
    conn.execute_batch(
        "PRAGMA journal_mode=TRUNCATE;
         PRAGMA synchronous=NORMAL;
         PRAGMA temp_store=MEMORY;
         PRAGMA cache_size=-65536;
         PRAGMA mmap_size=536870912;
         PRAGMA busy_timeout=5000;",
    )?;
    Ok(conn)
}
pub fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS messages(
            id INTEGER PRIMARY KEY,
            message_id TEXT NOT NULL DEFAULT '',
            thrid TEXT NOT NULL DEFAULT '',
            subject TEXT NOT NULL DEFAULT '',
            from_name TEXT NOT NULL DEFAULT '',
            from_email TEXT NOT NULL DEFAULT '',
            to_addr TEXT NOT NULL DEFAULT '',
            date_ts INTEGER NOT NULL DEFAULT 0,
            date_hdr TEXT NOT NULL DEFAULT '',
            labels TEXT NOT NULL DEFAULT '',
            sender TEXT NOT NULL DEFAULT '',
            snippet TEXT NOT NULL DEFAULT '',
            body TEXT NOT NULL DEFAULT '',
            has_html INTEGER NOT NULL DEFAULT 0,
            att_count INTEGER NOT NULL DEFAULT 0,
            att_json TEXT NOT NULL DEFAULT '[]',
            off INTEGER NOT NULL DEFAULT 0,
            len INTEGER NOT NULL DEFAULT 0,
            size INTEGER NOT NULL DEFAULT 0,
            cc TEXT NOT NULL DEFAULT '',
            bcc TEXT NOT NULL DEFAULT '',
            delivered_to TEXT NOT NULL DEFAULT '',
            headers TEXT NOT NULL DEFAULT '',
            marks TEXT NOT NULL DEFAULT ''
         );
         CREATE INDEX IF NOT EXISTS idx_messages_date ON messages(date_ts DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_messages_thrid ON messages(thrid, date_ts);
         CREATE INDEX IF NOT EXISTS idx_messages_msgid ON messages(message_id);
         CREATE INDEX IF NOT EXISTS idx_messages_size ON messages(size);
         CREATE TABLE IF NOT EXISTS read_state(msg_id INTEGER PRIMARY KEY, seen_at INTEGER NOT NULL DEFAULT 0);
         CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
            subject, sender, body,
            content='messages', content_rowid='id',
            tokenize='porter unicode61 remove_diacritics 2'
         );",
    )?;
    Ok(())
}

pub fn set_meta(conn: &Connection, k: &str, v: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
        params![k, v],
    )?;
    Ok(())
}
pub fn get_meta(conn: &Connection, k: &str) -> Option<String> {
    conn.query_row("SELECT v FROM meta WHERE k=?1", params![k], |r| {
        r.get::<_, String>(0)
    })
    .ok()
}
pub fn index_up_to_date(conn: &Connection, mbox: &Path) -> bool {
    let md = match std::fs::metadata(mbox) {
        Ok(m) => m,
        Err(_) => return false,
    };
    let size = md.len().to_string();
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default();
    schema_ok(conn)
        && get_meta(conn, "magic").as_deref() == Some(MAGIC)
        && get_meta(conn, "mbox_size").as_deref() == Some(size.as_str())
        && get_meta(conn, "mbox_mtime").as_deref() == Some(mtime.as_str())
        && get_meta(conn, "messages").map(|s| s != "0").unwrap_or(false)
}
pub struct BuildProgress {
    pub done: usize,
    pub bytes: u64,
    pub total_bytes: u64,
}

/// Stream the whole mbox file once, parse every message and store the result.
pub fn build_index(
    mbox: &Path,
    conn: &mut Connection,
    progress: &mut dyn FnMut(BuildProgress),
) -> Result<u64, String> {
    conn.execute_batch(
        "PRAGMA synchronous=OFF;
         PRAGMA journal_mode=OFF;
         PRAGMA wal_autocheckpoint=0;",
    )
    .map_err(|e| e.to_string())?;

    let total_bytes = std::fs::metadata(mbox).map(|m| m.len()).unwrap_or(0);
    let mut scanner = Scanner::open(mbox).map_err(|e| format!("cannot open mbox: {e}"))?;

    let mut ins_msg = conn
        .prepare(
            "INSERT INTO messages(id,message_id,thrid,subject,from_name,from_email,to_addr,
                date_ts,date_hdr,labels,sender,snippet,body,has_html,att_count,att_json,
                off,len,size,cc,bcc,delivered_to,headers,marks)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,
                     ?20,?21,?22,?23,?24)",
        )
        .map_err(|e| e.to_string())?;
    let mut ins_fts = conn
        .prepare("INSERT INTO messages_fts(rowid,subject,sender,body) VALUES(?1,?2,?3,?4)")
        .map_err(|e| e.to_string())?;

    conn.execute_batch("BEGIN").map_err(|e| e.to_string())?;
    let mut next_id: i64 = conn
        .query_row("SELECT COALESCE(MAX(id),0)+1 FROM messages", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(1);
    let mut owner = String::new();
    let mut batch = 0usize;
    let mut last_tick = std::time::Instant::now();

    loop {
        let raw = scanner
            .next()
            .map_err(|e| format!("read error: {e}"))?;
        let Some(raw) = raw else { break };
        let RawMessage {
            offset,
            length,
            body_offset,
            bytes,
        } = raw;
        let parsed: ParsedMessage = mail::parse_message(&bytes);
        if owner.is_empty() && !parsed.delivered_to.is_empty() {
            owner = parsed.delivered_to.clone();
        }
        let sender = format!("{} {}", parsed.from_name, parsed.from_email)
            .trim()
            .to_string();
        let labels = normalise_labels(&parsed.labels);
        let snippet = make_snippet(&parsed.body_text);
        let att_json = serde_json::to_string(&parsed.attachments)
            .unwrap_or_else(|_| "[]".to_string());

        let _ = ins_msg.execute(params![
            next_id,
            parsed.message_id,
            thread_key(&parsed.thrid, &parsed.thread_root, &parsed.message_id),
            parsed.subject,
            parsed.from_name,
            parsed.from_email,
            parsed.to,
            parsed.date_ts,
            parsed.date_hdr,
            labels,
            sender,
            snippet,
            parsed.body_text,
            parsed.has_html as i32,
            parsed.attachments.len() as i32,
            att_json,
            offset as i64,
            length as i64,
            length as i64,
            parsed.cc,
            parsed.bcc,
            parsed.delivered_to.to_ascii_lowercase(),
            header_block(&bytes, body_offset),
            marks_col(&parsed.marks),
        ]);
        let _ = ins_fts.execute(params![
            next_id,
            parsed.subject,
            sender,
            parsed.body_text
        ]);
        next_id += 1;
        batch += 1;

        if batch >= 250 {
            batch = 0;
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            conn.execute_batch("BEGIN").map_err(|e| e.to_string())?;
            progress(BuildProgress {
                done: scanner.messages as usize,
                bytes: offset,
                total_bytes,
            });
        }
        if last_tick.elapsed().as_secs() >= 1 {
            last_tick = std::time::Instant::now();
            progress(BuildProgress {
                done: scanner.messages as usize,
                bytes: offset,
                total_bytes,
            });
        }
    }
    conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
    progress(BuildProgress {
        done: scanner.messages as usize,
        bytes: total_bytes,
        total_bytes,
    });

    conn.execute_batch("PRAGMA journal_mode=TRUNCATE; PRAGMA synchronous=NORMAL;")
        .map_err(|e| e.to_string())?;
    set_meta(conn, "magic", MAGIC).map_err(|e| e.to_string())?;
    set_meta(
        conn,
        "mbox_size",
        &std::fs::metadata(mbox).map(|m| m.len().to_string()).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    set_meta(
        conn,
        "mbox_mtime",
        &std::fs::metadata(mbox)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs().to_string())
            .unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    set_meta(conn, "messages", &scanner.messages.to_string()).map_err(|e| e.to_string())?;
    set_meta(conn, "owner", &owner).map_err(|e| e.to_string())?;
    set_meta(conn, "indexed_at", &now_iso()).map_err(|e| e.to_string())?;
    set_meta(conn, "max_message", &scanner.max_message.to_string()).map_err(|e| e.to_string())?;
    let _ = conn.execute_batch("ANALYZE;");
    Ok(scanner.messages)
}

fn now_iso() -> String {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|x| x.as_secs())
        .unwrap_or(0);
    format!("{}", d)
}

/// Record that these messages have been opened (read state lives beside the
/// mbox, never in it).
pub fn mark_read(conn: &Connection, ids: &[i64]) -> rusqlite::Result<()> {
    let now = now_iso();
    let mut stmt = conn.prepare("INSERT OR IGNORE INTO read_state(msg_id, read_at) VALUES(?1, ?2)")?;
    for id in ids {
        stmt.execute(params![*id, now])?;
    }
    Ok(())
}

/// Store labels with surrounding commas so matching is exact: `,Inbox,Starred,`.
pub fn normalise_labels(labels: &[String]) -> String {
    let mut out = String::from(",");
    for l in labels {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        out.push_str(&t.to_ascii_lowercase());
        out.push(',');
    }
    if out.len() == 1 {
        return String::new();
    }
    out
}

/// A short plain-text preview for the message list.
fn make_snippet(body: &str) -> String {
    let flat = body.replace('\n', " ");
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().take(220).collect();
    chars.into_iter().collect()
}

/// Key used to group messages into conversations: Google's thread id when the
/// export has one, otherwise the root Message-ID of the reply chain.
fn thread_key(thrid: &str, thread_root: &str, message_id: &str) -> String {
    if !thrid.is_empty() {
        return thrid.to_string();
    }
    if !thread_root.is_empty() {
        return thread_root.to_string();
    }
    if !message_id.is_empty() {
        return message_id.to_string();
    }
    String::new()
}

/// Store the has: markers with surrounding commas so matching is exact.
fn marks_col(marks: &[&'static str]) -> String {
    let mut out = String::from(",");
    for m in marks {
        out.push_str(m);
        out.push(',');
    }
    out
}
