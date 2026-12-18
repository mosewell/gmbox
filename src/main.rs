//! gmbox - a single executable, read-only mbox reader with a Gmail look and feel.
//!
//! Run it and it asks where the mbox file is (offering every .mbox found next to
//! the executable as a suggestion), builds a search index beside it, then serves
//! the reader on a local port and opens it in the browser.

mod index;
mod mail;
mod query;
mod mboxscan;
mod server;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where the run log goes: beside the executable, or the temp directory when
/// that folder is not writable.  A console window that closes the instant the
/// process exits would otherwise swallow every message, so the trail has to
/// outlive the window.
static LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

fn log_path() -> Option<PathBuf> {
    let cached = LOG.lock().unwrap().clone();
    if cached.is_some() {
        return cached;
    }
    let candidates = [
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("gmbox.log"))),
        Some(std::env::temp_dir().join("gmbox.log")),
    ];
    for c in candidates.into_iter().flatten() {
        if std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&c)
            .is_ok()
        {
            *LOG.lock().unwrap() = Some(c.clone());
            return Some(c);
        }
    }
    None
}

fn log(line: &str) {
    let Some(path) = log_path() else { return };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{secs}] {line}");
        let _ = f.flush();
    }
}

/// Hold the window open so the message above cannot disappear with the process.
fn pause_if_console() {
    if !stdin_interactive() {
        return;
    }
    print!("\nPress Enter to close this window... ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

fn main() {
    // A panic in a console app is invisible if the window closes with it.
    std::panic::set_hook(Box::new(|info| {
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "panic".to_string()
        };
        let where_ = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        log(&format!("panic: {msg} ({where_})"));
        eprintln!("\nerror: {msg}\n  at {where_}");
        match log_path() {
            Some(p) => eprintln!("(details in {})", p.display()),
            None => eprintln!("(no run log could be written)"),
        }
        pause_if_console();
    }));

    log(&format!(
        "gmbox {} starting (exe: {}, cwd: {})",
        env!("CARGO_PKG_VERSION"),
        std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
        std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default()
    ));

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(args) {
        log(&format!("failed: {e}"));
        eprintln!("\nerror: {e}");
        if let Some(p) = log_path() {
            eprintln!("(details in {})", p.display());
        }
        pause_if_console();
        std::process::exit(1);
    }
}

struct Options {
    mbox: Option<PathBuf>,
    port: u16,
    no_browser: bool,
    reindex: bool,
}

fn parse_args(args: Vec<String>) -> Result<Options, String> {
    let mut o = Options {
        mbox: None,
        port: 0,
        no_browser: false,
        reindex: false,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mbox" | "-m" => {
                i += 1;
                o.mbox = Some(PathBuf::from(args.get(i).ok_or("--mbox needs a path")?));
            }
            "--port" | "-p" => {
                i += 1;
                o.port = args.get(i).ok_or("--port needs a number")?.parse().map_err(|_| "bad port")?;
            }
            "--no-browser" => o.no_browser = true,
            "--reindex" => o.reindex = true,
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other => {
                if other.starts_with('-') {
                    return Err(format!("unknown option {other}"));
                }
                o.mbox = Some(PathBuf::from(other));
            }
        }
        i += 1;
    }
    Ok(o)
}

fn print_usage() {
    println!(
        "gmbox - read an mbox mailbox in a Gmail style reader\n\n\
         usage: gmbox [options] [path-to-mbox]\n\n\
         options:\n\
         \x20 -m, --mbox <path>   mbox file to open (skips the prompt)\n\
         \x20 -p, --port <n>      port to serve on (0 = pick a free port)\n\
         \x20     --no-browser    do not open a web browser\n\
         \x20     --reindex       rebuild the search index\n\
         \x20 -h, --help          show this help\n\n\
         The search index is stored next to the mbox file with the same name and\n\
         a .db extension.  The mbox file itself is never modified."
    );
}

fn run(args: Vec<String>) -> Result<(), String> {
    let opts = parse_args(args)?;

    println!("gmbox  \u{2500}  a Gmail style reader for mbox files");
    println!();

    let suggestions = suggestions();
    log(&format!(
        "searched {} for .mbox files: {}",
        suggestions.len(),
        suggestions
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let mbox = match opts.mbox {
        Some(p) => resolve_path(&p.to_string_lossy())?,
        None => prompt_for_mbox(&suggestions)?,
    };

    log(&format!("mbox: {}", mbox.display()));
    let meta = std::fs::metadata(&mbox).map_err(|e| format!("{}: {e}", mbox.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", mbox.display()));
    }
    let db_path = index::db_path_for(&mbox);
    let name = mbox
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mbox".into());

    let rw = true;
    let mut conn = index::open_db(&db_path, rw).map_err(|e| format!("cannot open index {}: {e}", db_path.display()))?;
    index::init_schema(&conn).map_err(|e| e.to_string())?;

    if opts.reindex {
        conn.execute_batch("DELETE FROM messages; DELETE FROM messages_fts; DELETE FROM read_state;")
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM meta", []).ok();
    }

    if index::index_up_to_date(&conn, &mbox) {
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap_or(0);
        log(&format!("using existing index {} ({n} messages)", db_path.display()));
        println!("Using existing index {} ({n} messages)", db_path.display());
    } else {
        log(&format!("indexing {} into {}", mbox.display(), db_path.display()));
        println!("Indexing {} into {}", mbox.display(), db_path.display());
        println!("(the mbox file is only ever read, never written)");
        println!();
        let start = Instant::now();
        let _conn_for_progress = &conn;
        let counter = Arc::new(Mutex::new((0u64, 0u64)));
        let c2 = counter.clone();
        let total = meta.len();
        let mut last = Instant::now();
        let mut progress = move |p: index::BuildProgress| {
            let _ = _conn_for_progress;
            let mut g = c2.lock().unwrap();
            g.0 = p.done as u64;
            g.1 = p.bytes;
            if last.elapsed() >= Duration::from_millis(120) || p.bytes >= p.total_bytes {
                last = Instant::now();
                let pct = if p.total_bytes == 0 {
                    100
                } else {
                    (p.bytes * 100 / p.total_bytes).min(100)
                };
                print!(
                    "\r  {:>7} messages read  {:>3}%  {} of {}  {:.0} MB/s   ",
                    p.done,
                    pct,
                    human_size(p.bytes),
                    human_size(total),
                    p.bytes as f64 / 1_048_576.0 / start.elapsed().as_secs_f64().max(0.001)
                );
                let _ = std::io::stdout().flush();
            }
        };
        let count = index::build_index(&mbox, &mut conn, &mut progress)?;
        println!("\r  indexed {count} messages in {:.1}s{:<24}", start.elapsed().as_secs_f64(), " ");
        let _ = std::io::stdout().flush();
    }

    let owner = index::get_meta(&conn, "owner").unwrap_or_default();
    let state = Arc::new(server::State {
        conn: Mutex::new(conn),
        mbox: mbox.clone(),
        mbox_file: Mutex::new(
            std::fs::OpenOptions::new()
                .read(true)
                .open(&mbox)
                .map_err(|e| format!("cannot open mbox for reading: {e}", ))?,
        ),
        name: name.clone(),
        owner: owner.clone(),
    });

    let port = server::start(state, opts.port).map_err(|e| format!("cannot start server: {e}"))?;
    let url = format!("http://127.0.0.1:{port}/");
    println!();
    println!("  mbox    {}", mbox.display());
    if !owner.is_empty() {
        println!("  account {owner}");
    }
    println!("  index   {} (read-only view of the mbox)", db_path.display());
    println!();
    log(&format!("serving {url}"));
    println!("  Reader ready at {url}");
    println!("  Press Enter (or type q) to stop gmbox.");
    println!();

    if !opts.no_browser {
        open_browser(&url);
    }

    install_ctrl_handler();
    spawn_quit_watcher();

    // Keep serving until the quit watcher, Ctrl+C or the window close says otherwise.
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Stop the reader from the console: the process has been serving for as long
/// as anyone wants it to, so a single Enter in its window is the friendliest
/// way out.  `q`, `quit` and `exit` work too.
fn spawn_quit_watcher() {
    std::thread::spawn(|| {
        let mut line = String::new();
        loop {
            line.clear();
            match std::io::stdin().read_line(&mut line) {
                Ok(0) => return, // stdin closed; nothing left to listen for
                Ok(_) => {
                    let cmd = line.trim().to_ascii_lowercase();
                    if cmd.is_empty() || cmd == "q" || cmd == "quit" || cmd == "exit" {
                        break;
                    }
                }
                Err(_) => return,
            }
        }
        shutdown(0);
    });
}

fn shutdown(code: i32) {
    log("stopping");
    eprintln!("\nStopped. You can close this window.");
    let _ = std::io::stderr().flush();
    std::process::exit(code);
}

/// Turn Ctrl+C / Ctrl+Break / closing the window into the same clean stop, so
/// the goodbye message is printed and the run log says how it ended.
#[cfg(windows)]
fn install_ctrl_handler() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    const CTRL_C: u32 = 0;
    const CTRL_BREAK: u32 = 1;
    const CTRL_CLOSE: u32 = 2;
    const CTRL_LOGOFF: u32 = 5;
    const CTRL_SHUTDOWN: u32 = 6;

    unsafe extern "system" fn on_event(kind: u32) -> i32 {
        match kind {
            CTRL_C | CTRL_BREAK | CTRL_CLOSE | CTRL_LOGOFF | CTRL_SHUTDOWN => {
                shutdown(0);
                1
            }
            _ => 0,
        }
    }

    unsafe {
        SetConsoleCtrlHandler(Some(on_event), 1);
    }
}

#[cfg(not(windows))]
fn install_ctrl_handler() {}

/// Look for mbox files next to the executable (and in the current directory).
fn suggestions() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd);
    }
    dirs.push(PathBuf::from("data"));
    for d in dirs {
        let rd = match std::fs::read_dir(&d) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let mut found: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .map(|e| e.eq_ignore_ascii_case("mbox"))
                        .unwrap_or(false)
            })
            .collect();
        found.sort_by_key(|p| std::cmp::Reverse(
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
        ));
        for f in found {
            let canon = std::fs::canonicalize(&f).unwrap_or(f.clone());
            if !out.iter().any(|o| {
                std::fs::canonicalize(o).map(|c| c == canon).unwrap_or(false)
            }) {
                out.push(f);
            }
        }
    }
    out
}

fn resolve_path(raw: &str) -> Result<PathBuf, String> {
    let mut s = raw.trim().to_string();
    if (s.starts_with('"') && s.ends_with('"') && s.len() > 1)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() > 1)
    {
        s = s[1..s.len() - 1].to_string();
    }
    if s == "~" {
        if let Ok(h) = std::env::var("HOME") {
            return Ok(PathBuf::from(h));
        }
    }
    if s.starts_with("~/") {
        if let Ok(h) = std::env::var("HOME") {
            return Ok(PathBuf::from(h).join(&s[2..]));
        }
    }
    let p = PathBuf::from(&s);
    if p.exists() {
        return Ok(p);
    }
    // Maybe the user typed just the file name.
    for dir in suggestions_dirs() {
        let cand = dir.join(&s);
        if cand.exists() {
            return Ok(cand);
        }
    }
    Err(format!("no such file: {raw}"))
}

fn suggestions_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd);
    }
    dirs.push(PathBuf::from("data"));
    dirs
}

/// True when stdin is attached to a console.  A GUI-subsystem process started
/// from Explorer has no console, so the prompt below would just hit EOF.
fn stdin_interactive() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(which: u32) -> *mut core::ffi::c_void;
            fn GetConsoleMode(handle: *mut core::ffi::c_void, mode: *mut u32) -> i32;
        }
        const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6; // (HANDLE)-10
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0u32;
            !h.is_null() && GetConsoleMode(h, &mut mode) != 0
        }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

fn prompt_for_mbox(suggestions: &[PathBuf]) -> Result<PathBuf, String> {
    if !stdin_interactive() {
        return match suggestions.first() {
            Some(p) => {
                println!("(no console input - using {})", p.display());
                Ok(p.clone())
            }
            None => Err(format!(
                "no .mbox file found next to the executable, and no console to ask for one; \
                 put a .mbox beside gmbox.exe, or pass its path as an argument.\
                 Looked in: {}",
                suggestions_dirs()
                    .iter()
                    .map(|d| d.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        };
    }
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    loop {
        println!("Where is the mbox file?");
        if suggestions.is_empty() {
            println!("  (no .mbox files found next to the executable - type a full path)");
        } else {
            for (i, p) in suggestions.iter().enumerate() {
                let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                println!("  [{}] {}  ({})", i + 1, p.display(), human_size(size));
            }
            println!("  Enter a number, or type a path.");
        }
        print!("> ");
        let _ = std::io::stdout().flush();
        let Some(Ok(line)) = lines.next() else {
            return Err("no input".into());
        };
        let line = line.trim();
        if line.is_empty() {
            if suggestions.len() == 1 {
                return Ok(suggestions[0].clone());
            }
            println!("  please choose one of the suggestions above, or type a path.");
            continue;
        }
        if let Ok(n) = line.parse::<usize>() {
            if n >= 1 && n <= suggestions.len() {
                return Ok(suggestions[n - 1].clone());
            }
            println!("  {} is not one of the suggestions.", n);
            continue;
        }
        return resolve_path(line);
    }
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} {}", UNITS[0])
    } else if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

fn open_browser(url: &str) {
    #[cfg(target_os = "linux")]
    let candidates: &[&str] = &[
        "xdg-open",
        "gio",
        "sensible-browser",
        "x-www-browser",
    ];
    #[cfg(target_os = "macos")]
    let candidates: &[&str] = &["open"];
    #[cfg(target_os = "windows")]
    let candidates: &[&str] = &["cmd"];
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let candidates: &[&str] = &[];

    for prog in candidates {
        let mut cmd = std::process::Command::new(prog);
        #[cfg(target_os = "linux")]
        if *prog == "gio" {
            cmd.args(["open", url]);
        } else {
            cmd.arg(url);
        }
        #[cfg(target_os = "macos")]
        cmd.arg(url);
        #[cfg(target_os = "windows")]
        cmd.args(["/c", "start", "", url]);
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = cmd;
            continue;
        }
        if cmd.spawn().is_ok() {
            return;
        }
    }
    eprintln!("  (could not open a browser automatically)");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_first_message() {
        let path = std::path::Path::new("data/adele.mbox");
        if !path.exists() {
            return;
        }
        let mut scanner = mboxscan::Scanner::open(path).unwrap();
        let raw = scanner.next().unwrap().unwrap();
        let p = mail::parse_message(&raw.bytes);
        println!("delivered_to={:?}", p.delivered_to);
        println!("subject={:?} from={:?} labels={:?}", p.subject, p.from_email, p.labels);
    }
}
