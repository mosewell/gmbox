//! Streaming mbox scanner.
//!
//! The mbox file is treated as strictly read-only: it is opened with
//! `OpenOptions::read(true)` and never written to.  Message boundaries are found
//! by scanning for the classic `From ` separator line, exactly as standard mbox
//! tools do (including the `>From ` un-escaping rule).  Only the byte offsets and
//! lengths of each message are kept, so memory usage stays flat regardless of
//! how large the mailbox is.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// One raw message as found in the mbox file.
pub struct RawMessage {
    /// Byte offset of the first header line within the mbox file.
    pub offset: u64,
    /// Byte length of the message (headers + body), excluding the separator.
    pub length: u64,
    /// Absolute byte offset of the first body byte (past the blank line).
    pub body_offset: u64,
    /// The message bytes, with `>From ` lines un-escaped.
    pub bytes: Vec<u8>,
}

/// True when a line looks like an mbox "From " separator line.
///
/// Standard mbox separators look like `From someone@example.com Fri Jul  4 ...`
/// or (Google Takeout) `From 12345@xxx Thu Dec 10 22:11:26 +0000 2026`.  We
/// require a four digit year near the end so that ordinary body lines which
/// happen to start with "From " are not mistaken for separators.
fn is_separator(line: &[u8]) -> bool {
    if !line.starts_with(b"From ") || line.len() < 12 {
        return false;
    }
    let tail = &line[line.len().saturating_sub(12)..];
    let mut digits = 0;
    for &b in tail.iter().rev() {
        if b.is_ascii_digit() {
            digits += 1;
        } else if b == b' ' || b == b'\r' || b == b'\n' {
            continue;
        } else {
            break;
        }
    }
    digits >= 4
}

pub struct Scanner {
    file: BufReader<File>,
    /// Bytes of the current message being accumulated.
    buf: Vec<u8>,
    /// Absolute offset of the start of the current message.
    msg_offset: u64,
    /// Absolute offset just past the header/body separator (blank line).
    body_offset: u64,
    /// True once the blank line ending the headers has been seen.
    in_body: bool,
    /// Set when the previous line ended, so we know a new line starts fresh.
    at_line_start: bool,
    /// Offset of the start of the line currently being read.
    line_offset: u64,
    file_size: u64,
    pub messages: u64,
    pub max_message: u64,
}

/// Upper bound on how much of a single message we keep in memory.  Larger
/// messages are still indexed (headers + offsets) but their body is truncated,
/// which only affects full-text search of very long attachments-heavy mails.
const MAX_BUFFERED: usize = 192 * 1024 * 1024;

impl Scanner {
    pub fn open(path: &Path) -> std::io::Result<Scanner> {
        let file = std::fs::OpenOptions::new().read(true).open(path)?;
        let file_size = file.metadata()?.len();
        Ok(Scanner {
            file: BufReader::with_capacity(1 << 20, file),
            buf: Vec::with_capacity(1 << 16),
            msg_offset: 0,
            body_offset: 0,
            in_body: false,
            at_line_start: true,
            line_offset: 0,
            file_size,
            messages: 0,
            max_message: 0,
        })
    }

    /// Read one raw message, or `None` at end of file.
    pub fn next(&mut self) -> std::io::Result<Option<RawMessage>> {
        let mut line: Vec<u8> = Vec::with_capacity(1024);
        loop {
            // read_until() appends, so start from an empty line every time.
            line.clear();
            let n = self.file.read_until(b'\n', &mut line)?;
            if n == 0 {
                break;
            }
            let start = self.line_offset;
            let has_nl = line[n - 1] == b'\n';
            let mut len = n;
            if has_nl {
                len -= 1;
                if len > 0 && line[len - 1] == b'\r' {
                    len -= 1;
                }
            }
            self.line_offset += n as u64;

            let blank = len == 0;
            let sep = self.at_line_start && is_separator(&line[..len]);

            if sep {
                // Finish the previous message before starting a new one.
                if !self.buf.is_empty() {
                    let msg = self.take_message(start);
                    return Ok(Some(msg));
                }
                // First separator of the file: begin the first message.
                self.msg_offset = start;
                self.buf.clear();
                self.buf.extend_from_slice(&line[..len]);
                self.buf.push(b'\n');
                self.in_body = false;
                self.at_line_start = false;
                continue;
            }

            if self.buf.is_empty() {
                // Content before the first separator (some mbox files start
                // directly with headers): treat it as the start of a message.
                self.msg_offset = start;
                self.in_body = false;
            }

            if blank && !self.in_body && !self.buf.is_empty() {
                self.in_body = true;
                self.body_offset = self.line_offset;
                self.buf.push(b'\n');
                self.at_line_start = true;
                continue;
            }

            // Un-escape ">From " lines and accumulate.
            let src = if !self.in_body && line.starts_with(b">From ") {
                &line[1..len]
            } else if self.in_body && len >= 6 && line[0] == b'>' && line[1..6] == *b"From " {
                &line[1..len]
            } else {
                &line[..len]
            };
            if self.buf.len() < MAX_BUFFERED {
                self.buf.extend_from_slice(src);
                self.buf.push(b'\n');
            } else if !self.in_body {
                // Still inside headers of an enormous message: keep going so we
                // can at least index its headers.
                self.buf.extend_from_slice(src);
                self.buf.push(b'\n');
            }
            self.at_line_start = true;
            line.clear();
        }

        if self.buf.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.take_message(self.file_size)))
    }

    fn take_message(&mut self, end: u64) -> RawMessage {
        self.messages += 1;
        let length = end.saturating_sub(self.msg_offset);
        if length > self.max_message {
            self.max_message = length;
        }
        let mut bytes = std::mem::take(&mut self.buf);
        // Normalise: messages end with a newline.
        if !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        let body_offset = if self.in_body && self.body_offset >= self.msg_offset {
            self.body_offset
        } else {
            0
        };
        self.buf = Vec::with_capacity(1 << 16);
        self.in_body = false;
        RawMessage {
            offset: self.msg_offset,
            length,
            body_offset,
            bytes,
        }
    }

    /// Seek and read the raw bytes of a message (used by the HTTP reader).
    pub fn read_message(file: &mut File, offset: u64, length: u64, cap: u64) -> std::io::Result<Vec<u8>> {
        file.seek(SeekFrom::Start(offset))?;
        let mut out = Vec::with_capacity(length.min(cap) as usize);
        file.by_ref().take(length).take(cap).read_to_end(&mut out)?;
        Ok(out)
    }
}

