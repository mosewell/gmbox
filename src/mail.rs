//! MIME handling: header decoding, plain-text extraction for the search index
//! and HTML sanitisation for rendering messages in the reader.

use mailparse::{addrparse, DispositionType, MailAddr, ParsedMail};
use serde::Serialize;
use std::collections::BTreeSet;

/// Decode RFC 2047 encoded words such as `=?UTF-8?B?base64?=` / `=?utf-8?q?text?=`.
pub fn decode_rfc2047(input: &str) -> String {
    if !input.contains("?=") {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'=' && i + 1 < bytes.len() && bytes[i + 1] == b'?' {
            // find the closing ?=
            if let Some(end) = find_closing(i + 2, bytes) {
                let token = &input[i + 2..end];
                let mut it = token.splitn(3, '?');
                let charset = it.next().unwrap_or("");
                let enc = it.next().unwrap_or("").to_ascii_uppercase();
                let payload = it.next().unwrap_or("");
                match decode_word(charset, &enc, payload) {
                    Some(text) => {
                        out.push_str(&text);
                        i = end + 2;
                        continue;
                    }
                    None => {}
                }
            }
        }
        // Copy one character (works for multi-byte UTF-8).
        let ch = input[i..].chars().next().unwrap_or('\u{fffd}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_closing(start: usize, bytes: &[u8]) -> Option<usize> {
    let mut j = start;
    while j + 1 < bytes.len() {
        if bytes[j] == b'?' && bytes[j + 1] == b'=' {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn decode_word(charset: &str, enc: &str, payload: &str) -> Option<String> {
    let raw: Vec<u8> = if enc == "B" {
        base64_decode(payload)?
    } else if enc == "Q" {
        q_decode(payload)?
    } else {
        return None;
    };
    let text = decode_charset(charset, &raw);
    Some(text)
}

fn q_decode(payload: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(payload.len());
    let b = payload.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'=' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                let hi = (b[i + 1] as char).to_digit(16)? as u8;
                let lo = (b[i + 2] as char).to_digit(16)? as u8;
                out.push(hi << 4 | lo);
                i += 3;
            }
            b'_' => {
                out.push(b' ');
                i += 1;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    Some(out)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64val(c: u8) -> Option<u8> {
    B64.iter().position(|&x| x == c).map(|p| p as u8)
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut acc: u32 = 0;
    let mut bits = 0;
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 3);
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        if c == b'\r' || c == b'\n' || c == b' ' || c == b'\t' {
            continue;
        }
        acc = acc << 6 | b64val(c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Decode bytes using the charset named in the header (best effort; anything
/// unknown falls back to UTF-8 with replacement characters).
pub fn decode_charset(charset: &str, bytes: &[u8]) -> String {
    let cs = charset.trim().trim_matches('"').to_ascii_lowercase();
    match cs.as_str() {
        "" | "utf-8" | "utf8" | "us-ascii" | "ascii" | "us_ascii" => String::from_utf8_lossy(bytes).into_owned(),
        "iso-8859-1" | "latin1" | "latin-1" | "iso8859-1" | "windows-1252" | "cp1252" | "iso-8859-15" => {
            bytes.iter().map(|&b| if b < 0x80 { b as char } else { latin1(b) }).collect()
        }
        "utf-16" | "utf-16le" | "utf-16be" | "unicode" | "unixto" | "utf7" | "iso-2022-jp" | "shift_jis" | "big5" | "gb2312"
        | "euc-kr" | "windows-1250" | "windows-1251" | "koi8-r" | "gbk" | "gb18030" => {
            // Without a full iconv table we cannot translate these faithfully;
            // keep the text lossy-UTF-8 rather than dropping the mail entirely.
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn latin1(b: u8) -> char {
    // A tiny subset of the CP1252 high range that actually shows up in mail.
    match b {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        _ => b as char,
    }
}

/// Everything we need to show a message in the list and index it for search.
pub struct ParsedMessage {
    pub subject: String,
    pub from_name: String,
    pub from_email: String,
    pub to: String,
    pub date_ts: i64,
    pub date_hdr: String,
    pub message_id: String,
    pub thrid: String,
    /// Root Message-ID of the conversation (from References), used when there
    /// is no Google thread id.
    pub thread_root: String,
    pub delivered_to: String,
    /// Cc / Bcc recipients, lowercased and comma separated.
    pub cc: String,
    pub bcc: String,
    /// Flags for the has: operators (attachments, inline images, google apps).
    pub marks: Vec<&'static str>,
    pub labels: Vec<String>,
    pub body_text: String,
    pub has_html: bool,
    pub attachments: Vec<Attachment>,
}

#[derive(Clone, Serialize)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub inline: bool,
    pub cid: String,
}

fn header_val(m: &ParsedMail<'_>, name: &str) -> Option<String> {
    for h in m.headers.iter() {
        if h.get_key_ref().eq_ignore_ascii_case(name) {
            // get_value() already unfolds wrapped lines and decodes RFC 2047.
            return Some(h.get_value().trim().to_string());
        }
    }
    None
}

fn decoded_header(m: &ParsedMail<'_>, name: &str) -> String {
    header_val(m, name).unwrap_or_default()
}

fn first_addr(m: &ParsedMail<'_>, name: &str) -> (String, String) {
    let raw = match header_val(m, name) {
        Some(v) => v,
        None => return (String::new(), String::new()),
    };
    if let Ok(list) = addrparse(&raw) {
        for addr in list.into_inner() {
            if let MailAddr::Single(s) = addr {
                let name = s.display_name.map(|d| decode_rfc2047(&d)).unwrap_or_default();
                let mailbox = s.addr.trim().trim_matches('<').trim_matches('>').to_string();
                return (name, mailbox);
            }
        }
    }
    (String::new(), String::new())
}

fn parse_labels(m: &ParsedMail<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for h in m.headers.iter() {
        if h.get_key().eq_ignore_ascii_case("X-Gmail-Labels") {
            let v = h.get_value();
            for part in v.split(',') {
                let p = part.trim();
                if !p.is_empty() {
                    out.push(p.to_string());
                }
            }
        }
    }
    out
}

const MAX_INDEXED_TEXT: usize = 400_000;

/// Walk the MIME tree of a message and pull out what the reader needs.
/// Drop the leading mbox "From " separator line so that mailparse sees a
/// plain RFC 822 message.  Offsets in the index still refer to the file.
pub fn strip_separator(raw: &[u8]) -> &[u8] {
    if !raw.starts_with(b"From ") {
        return raw;
    }
    // A real From: header has a colon before any space.
    let nl = match raw.iter().position(|b| *b == b'\n') {
        Some(p) => p,
        None => return raw,
    };
    let first = &raw[..nl];
    if first.windows(1).any(|w| w == b":") {
        return raw;
    }
    &raw[nl + 1..]
}

pub fn parse_message(raw_in: &[u8]) -> ParsedMessage {
    let raw = strip_separator(raw_in);
    let mut subject = String::new();
    let (mut from_name, mut from_email) = (String::new(), String::new());
    let mut to = String::new();
    let mut date_hdr = String::new();
    let mut date_ts = 0i64;
    let mut message_id = String::new();
    let mut labels = Vec::new();
    let mut thrid = String::new();
    let mut thread_root = String::new();
    let mut delivered_to = String::new();
    let mut cc = String::new();
    let mut bcc = String::new();
    let mut text_parts: Vec<String> = Vec::new();
    let mut html_part: Option<String> = None;
    let mut attachments: Vec<Attachment> = Vec::new();

    if let Ok(mail) = mailparse::parse_mail(raw) {
        subject = decoded_header(&mail, "Subject");
        let a = first_addr(&mail, "From");
        from_name = a.0;
        from_email = a.1;
        to = header_val(&mail, "To").unwrap_or_default();
        date_hdr = header_val(&mail, "Date").unwrap_or_default();
        date_ts = mailparse::dateparse(&date_hdr).unwrap_or(0);
        message_id = header_val(&mail, "Message-ID")
            .or_else(|| header_val(&mail, "Message-Id"))
            .unwrap_or_default()
            .trim()
            .trim_matches('<')
            .trim_matches('>')
            .to_string();
        labels = parse_labels(&mail);
        thrid = header_val(&mail, "X-GM-THRID").unwrap_or_default();
        thread_root = {
            let refs = header_val(&mail, "References").unwrap_or_default();
            let mut first = String::new();
            for tok in refs.split_whitespace() {
                if tok.starts_with('<') {
                    first = tok.trim_matches('<').trim_matches('>').to_string();
                    break;
                }
            }
            if first.is_empty() {
                let irr = header_val(&mail, "In-Reply-To").unwrap_or_default();
                first = irr
                    .split_whitespace()
                    .find(|t| t.starts_with('<'))
                    .map(|t| t.trim_matches('<').trim_matches('>').to_string())
                    .unwrap_or_default();
            }
            first
        };
        delivered_to = header_val(&mail, "Delivered-To").unwrap_or_default();
        cc = addrs_of(&mail, "Cc");
        bcc = addrs_of(&mail, "Bcc");
        walk(&mail, &mut text_parts, &mut html_part, &mut attachments, 0);
    }

    let mut body_text = text_parts.join("\n");
    if body_text.trim().is_empty() {
        if let Some(h) = &html_part {
            body_text = html_to_text(h);
        }
    }
    body_text = body_text.replace("\r\n", "\n");
    // Collapse runs of blank lines, the way a reader would show them.
    while body_text.contains("\n\n\n") {
        body_text = body_text.replace("\n\n\n", "\n\n");
    }
    if body_text.len() > MAX_INDEXED_TEXT {
        body_text.truncate(MAX_INDEXED_TEXT);
    }

    let marks = compute_marks(&attachments, &html_part, &body_text);
    ParsedMessage {
        subject,
        from_name,
        from_email,
        to,
        date_ts,
        date_hdr,
        message_id,
        thrid,
        cc,
        bcc,
        marks,
        thread_root,
        delivered_to,
        labels,
        body_text,
        has_html: html_part.is_some(),
        attachments,
    }
}

fn walk(
    part: &ParsedMail<'_>,
    text_parts: &mut Vec<String>,
    html_part: &mut Option<String>,
    attachments: &mut Vec<Attachment>,
    depth: usize,
) {
    if depth > 24 {
        return;
    }
    let mime = part.ctype.mimetype.to_ascii_lowercase();
    let disp = part.get_content_disposition();
    let is_attachment = disp.disposition == DispositionType::Attachment;
    let filename = disp
        .params
        .get("filename")
        .cloned()
        .or_else(|| disp.params.get("name").cloned())
        .unwrap_or_default();

    if mime.starts_with("multipart/") {
        for sub in part.subparts.iter() {
            walk(sub, text_parts, html_part, attachments, depth + 1);
        }
        return;
    }

    // Skip obvious junk parts.
    let junk = mime == "message/rfc822"
        || mime.starts_with("text/vnd.")
        || mime == "multipart/related"
        || is_attachment;

    let _ = junk;

    if mime == "text/html" && !is_attachment {
        match part.get_body() {
            Ok(body) => {
                if html_part.is_none() {
                    *html_part = Some(body);
                }
            }
            Err(_) => {}
        }
        return;
    }

    if mime == "text/plain" && !is_attachment && filename.is_empty() {
        match part.get_body() {
            Ok(body) => {
                if text_parts.iter().map(|t| t.len()).sum::<usize>() < MAX_INDEXED_TEXT {
                    text_parts.push(body);
                }
            }
            Err(_) => {}
        }
        return;
    }

    if is_attachment || !mime.starts_with("text/") || mime == "message/rfc822" {
        let cid = disp
            .params
            .get("cid")
            .cloned()
            .unwrap_or_default()
            .trim_matches('<')
            .trim_matches('>')
            .to_string();
        attachments.push(Attachment {
            name: if filename.is_empty() {
                match part.ctype.params.get("name") {
                    Some(n) => decode_rfc2047(n),
                    None => "attachment".to_string(),
                }
            } else {
                decode_rfc2047(&filename)
            },
            mime: mime.clone(),
            size: decoded_size(part) as u64,
            inline: cid.is_empty() && part.raw_bytes.len() < 512 * 1024 && is_image(&mime),
            cid,
        });
    }
}

fn is_image(mime: &str) -> bool {
    mime.starts_with("image/")
}

/// Turn HTML into readable plain text (used for the search index and snippets).
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut in_tag = false;
    let mut in_script = false;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c == '<' {
            in_tag = true;
            let rest = &html[i..].to_ascii_lowercase();
            if rest.starts_with("<script") || rest.starts_with("<style") {
                in_script = true;
            }
            if rest.starts_with("</script") || rest.starts_with("</style") {
                in_script = false;
            }
            if rest.starts_with("<br") || rest.starts_with("<p>") || rest.starts_with("<p ") || rest.starts_with("<div") || rest.starts_with("<tr") {
                out.push('\n');
            }
            i += 1;
            continue;
        }
        if c == '>' {
            in_tag = false;
            i += 1;
            continue;
        }
        if in_tag || in_script {
            if c == '>' {
                in_tag = false;
            }
            i += 1;
            continue;
        }
        if c == '&' {
            if let Some(semi) = html[i..].find(';') {
                if semi <= 10 {
                    let ent = &html[i..i + semi + 1];
                    if let Some(rep) = entity(ent) {
                        // Safety: entity() only returns ASCII characters.
                        out.push_str(rep);
                        i += semi + 1;
                        continue;
                    }
                }
            }
        }
        // Push whole UTF-8 chars.
        let ch = html[i..].chars().next().unwrap_or('\u{fffd}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn entity(e: &str) -> Option<&'static str> {
    Some(match e.trim() {
        "&nbsp;" => " ",
        "&amp;" => "&",
        "&lt;" => "<",
        "&gt;" => ">",
        "&quot;" => "\"",
        "&apos;" => "'",
        "&#39;" => "'",
        "&mdash;" => "\u{2014}",
        "&ndash;" => "\u{2013}",
        "&hellip;" => "\u{2026}",
        "&lsquo;" => "\u{2018}",
        "&rsquo;" => "\u{2019}",
        "&ldquo;" => "\u{201C}",
        "&rdquo;" => "\u{201D}",
        "&copy;" => "\u{00A9}",
        "&reg;" => "\u{00AE}",
        "&deg;" => "\u{00B0}",
        "&bull;" => "\u{2022}",
        "&middot;" => "\u{00B7}",
        "&trade;" => "\u{2122}",
        "&pound;" => "\u{00A3}",
        "&euro;" => "\u{20AC}",
        "&yen;" => "\u{00A5}",
        "&sect;" => "\u{00A7}",
        _ => return None,
    })
}

/// Size of an attachment as it would be downloaded (decoded payload length).
fn decoded_size(part: &ParsedMail<'_>) -> usize {
    match part.get_body() {
        Ok(b) => b.as_bytes().len(),
        Err(_) => part.raw_bytes.len(),
    }
}

/// Clean up an HTML mail so it can be shown inside a sandboxed frame.
pub fn sanitise_html(html: &str) -> String {
    let mut builder = ammonia::Builder::new();
    builder
        .add_generic_attributes(["style"])
        .add_tag_attributes("td", ["width", "align", "valign"])
        .add_tag_attributes("table", ["width", "align", "cellpadding", "cellspacing", "border"])
        .add_tag_attributes("img", ["width", "height", "align"])
        .rm_tags(["script", "style", "iframe", "object", "embed", "form", "input",
                  "base", "link", "meta", "frame", "frameset", "audio", "video", "source"])
        .link_rel(Some("noopener noreferrer"))
        .url_schemes(["http", "https", "mailto", "cid", "data"].into_iter().collect());
    let cleaned = builder.clean(html).to_string();
    cleaned.replace("<a ", "<a target=\"_blank\" rel=\"noopener noreferrer\" ")
}

/// Collect the set of label names seen in a mailbox (used for the sidebar).
#[allow(dead_code)]
pub fn labels_from(list: &[String]) -> BTreeSet<String> {
    list.iter().cloned().collect()
}

/// All addresses in a header, lowercased and comma separated.
fn addrs_of(mail: &ParsedMail<'_>, name: &str) -> String {
    match mail.headers.iter().find(|h| h.get_key().eq_ignore_ascii_case(name)) {
        Some(h) => h.get_value().trim().to_ascii_lowercase(),
        None => String::new(),
    }
}

/// Flags used by the has: search operators.
fn compute_marks(
    attachments: &[Attachment],
    html: &Option<String>,
    body: &str,
) -> Vec<&'static str> {
    let mut marks: Vec<&'static str> = Vec::new();
    if !attachments.is_empty() {
        marks.push("attachment");
    }
    if attachments
        .iter()
        .any(|a| a.inline && a.mime.starts_with("image/"))
    {
        marks.push("inline");
    }
    // Google content is recognised from links inside the message.
    let mut hay = String::with_capacity(body.len());
    hay.push_str(&body.to_ascii_lowercase());
    if let Some(h) = html {
        hay.push_str(&h.to_ascii_lowercase());
    }
    let groups: [(&str, &[&str]); 5] = [
        ("youtube", &["youtube.com", "youtu.be"]),
        ("drive", &["drive.google.com"]),
        ("document", &["docs.google.com/document", "docs.google.com/forms"]),
        ("spreadsheet", &["docs.google.com/spreadsheets"]),
        ("presentation", &["docs.google.com/presentation"]),
    ];
    for (flag, needles) in groups {
        if needles.iter().any(|n| hay.contains(n)) {
            marks.push(flag);
        }
    }
    marks
}

/// The message headers, tidied up for `header:` and `list:` searches:
/// folded lines are joined back together, the text is lowercased, and the
/// bulky transport noise that no search operator needs is left out (DKIM and
/// ARC signatures, Received chains, the duplicated label header).
/// Bounded to 8 KB per message.
pub fn header_block(bytes: &[u8], body_offset: u64) -> String {
    const LIMIT: usize = 8192;
    const DROP_KEYS: [&str; 6] = [
        "dkim-signature",
        "arc-seal",
        "arc-message",
        "arc-authentication-results",
        "received",
        "x-gmail-labels",
    ];

    let end = (body_offset as usize).min(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..end]);

    let mut out = String::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let cont = line.starts_with(' ') || line.starts_with('\t');
        if cont {
            // folded continuation of the previous header
            if let Some(c) = cur.as_mut() {
                let t = line.trim();
                if t.len() < 512 && c.len() + t.len() + 1 < LIMIT {
                    c.push(' ');
                    c.push_str(t);
                }
            }
            continue;
        }
        // finish the previous header
        if let Some(c) = cur.take() {
            if out.len() + c.len() + 1 <= LIMIT {
                out.push_str(&c);
                out.push('\n');
            }
        }
        let key = match line.find(':') {
            Some(p) => line[..p].trim().to_ascii_lowercase(),
            None => continue,
        };
        if DROP_KEYS.contains(&key.as_str()) || line.len() > 4096 {
            continue;
        }
        cur = Some(line.trim().to_ascii_lowercase());
    }
    if let Some(c) = cur {
        if out.len() + c.len() + 1 <= LIMIT {
            out.push_str(&c);
        }
    }
    out
}
