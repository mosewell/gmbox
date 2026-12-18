//! Gmail-style search.
//!
//! The query language documented at
//! https://support.google.com/mail/answer/7190 is translated into two parts:
//!
//!   * an FTS5 expression, for the free text (words, phrases, OR / AND /
//!     AROUND n, grouping and the `subject:`/`from:` column filters), and
//!   * SQL conditions for the operators that filter on metadata
//!     (`is:`, `has:`, `in:`, `label:`, `size:`, `filename:`, dates, ...).
//!
//! Both are ANDed together, which is how Gmail combines search criteria.

/// One SQL condition plus its bound arguments.
type Cond = (String, Vec<String>);

#[derive(Clone, Debug)]
enum Tok {
    Word(String),
    Phrase(String),
    Op(String, String, bool),
    Group(String, String, bool),
    LParen,
    RParen,
    LBrace,
    RBrace,
    Or,
    And,
    Near(usize),
}

#[derive(Clone)]
enum Node {
    Fts(String),
    Sql(Cond),
    Not(Box<Node>),
    And(Vec<Node>),
    Or(Vec<Node>),
}

/// A search reduced to one boolean SQL expression plus its arguments.
pub struct Plan {
    pub sql: String,
    pub args: Vec<String>,
}

/// Read a "quoted string" starting at the opening quote.
fn read_quoted(chars: &[char], mut i: usize) -> (String, usize) {
    i += 1; // opening quote
    let mut s = String::new();
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c == '"' {
            break;
        }
        s.push(c);
    }
    (s, i)
}

/// Read a balanced "(...)" group, returning its raw text.
fn read_group(chars: &[char], mut i: usize) -> (String, usize) {
    // chars[i] == '('
    let mut depth = 0usize;
    let mut s = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '(' {
            depth += 1;
        } else if c == ')' {
            depth -= 1;
            if depth == 0 {
                i += 1;
                break;
            }
        }
        if depth > 0 || c != '(' {
            s.push(c);
        }
        i += 1;
    }
    (s, i)
}

fn is_op_key(w: &str) -> bool {
    !w.is_empty() && w.len() <= 12 && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Split the query into tokens, keeping `key:"value"` and `key:(a b)` together.
fn tokenize(q: &str) -> Vec<Tok> {
    let chars: Vec<char> = q.chars().collect();
    let n = chars.len();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0usize;

    while i < n {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '(' {
            out.push(Tok::LParen);
            i += 1;
            continue;
        }
        if c == ')' {
            out.push(Tok::RParen);
            i += 1;
            continue;
        }
        // Gmail also accepts curly braces as an OR group: {a b} == a OR b
        if c == '{' {
            out.push(Tok::LBrace);
            i += 1;
            continue;
        }
        if c == '}' {
            out.push(Tok::RBrace);
            i += 1;
            continue;
        }
        if c == '"' {
            let (s, j) = read_quoted(&chars, i);
            i = j;
            out.push(Tok::Phrase(s));
            continue;
        }

        // A bare word: up to whitespace, a quote or a parenthesis.
        let start = i;
        while i < n
            && !chars[i].is_whitespace()
            && chars[i] != '"'
            && chars[i] != '('
            && chars[i] != ')'
            && chars[i] != '{'
            && chars[i] != '}'
        {
            i += 1;
        }
        let word: String = chars[start..i].iter().collect();

        if word.eq_ignore_ascii_case("or") {
            out.push(Tok::Or);
            continue;
        }
        if word.eq_ignore_ascii_case("and") {
            out.push(Tok::And);
            continue;
        }
        if word.eq_ignore_ascii_case("around") {
            // AROUND n <two things>
            let mut j = i;
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            let mut num = String::new();
            while j < n && chars[j].is_ascii_digit() {
                num.push(chars[j]);
                j += 1;
            }
            if let Some(k) = usize::from_str_radix(&num, 10).ok() {
                out.push(Tok::Near(k));
                i = j;
                continue;
            }
            out.push(Tok::Word(word));
            continue;
        }

        // operator: key:value, or key: followed by a phrase / group.
        // A leading '-' negates the whole operator.
        let (word, neg) = match word.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (rest.to_string(), true),
            _ => (word.clone(), false),
        };
        if let Some(pos) = word.find(':') {
            let (key, val) = word.split_at(pos);
            let key = key.to_ascii_lowercase();
            let val = val[1..].to_string();
            if is_op_key(&key) {
                if val.is_empty() {
                    if i < n && chars[i] == '(' {
                        let (g, j) = read_group(&chars, i);
                        out.push(Tok::Group(key, g.trim().to_string(), neg));
                        i = j;
                        continue;
                    }
                    if i < n && chars[i] == '"' {
                        let (s, j) = read_quoted(&chars, i);
                        out.push(Tok::Op(key, s, neg));
                        i = j;
                        continue;
                    }
                    // operator with no value: ignore it
                    continue;
                }
                out.push(Tok::Op(key, val.trim_matches('"').to_string(), neg));
                continue;
            }
        }
        out.push(Tok::Word(word));
    }
    out
}

// ---------------------------------------------------------------- parsing

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Option<Parser> {
        if toks.is_empty() {
            None
        } else {
            Some(Parser { toks, pos: 0 })
        }
    }
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }
    fn starts_primary(&self) -> bool {
        matches!(
            self.peek(),
            Some(Tok::Word(_))
                | Some(Tok::Phrase(_))
                | Some(Tok::Op(..))
                | Some(Tok::LParen)
                | Some(Tok::LBrace)
        )
    }

    /// expr := seq (OR seq)*
    fn parse_expr(&mut self) -> Option<Node> {
        let first = self.parse_seq()?;
        let mut parts = vec![first];
        loop {
            let is_or = matches!(self.peek(), Some(Tok::Or));
            if is_or {
                self.pos += 1;
            } else if !self.starts_primary() {
                break;
            }
            match self.parse_seq() {
                Some(n) => parts.push(n),
                None => break,
            }
            if !is_or && parts.len() > 1 {
                // mixed OR and implicit AND: treat everything as one OR group
            }
        }
        if parts.len() == 1 {
            Some(parts.pop().unwrap())
        } else {
            Some(Node::Or(parts))
        }
    }

    /// seq := primary+   (juxtaposition means AND, as in Gmail)
    fn parse_seq(&mut self) -> Option<Node> {
        let mut parts: Vec<Node> = Vec::new();
        while let Some(t) = self.peek().cloned() {
            match t {
                Tok::Or => break,
                Tok::And => {
                    self.pos += 1;
                    continue;
                }
                Tok::RParen | Tok::RBrace => break,
                Tok::Near(k) => {
                    self.pos += 1;
                    let a = self.parse_primary();
                    let b = self.parse_primary();
                    let fa = a.as_ref().and_then(|n| match n { Node::Fts(x) => Some(x.clone()), _ => None });
                    let fb = b.as_ref().and_then(|n| match n { Node::Fts(x) => Some(x.clone()), _ => None });
                    let joined = match (fa, fb) {
                        (Some(x), Some(y)) => format!("NEAR({x} {y}, {k})"),
                        (Some(x), None) => x,
                        (None, Some(y)) => y,
                        (None, None) => return None,
                    };
                    parts.push(Node::Fts(joined));
                    continue;
                }
                _ => {}
            }
            match self.parse_primary() {
                Some(n) => parts.push(n),
                None => break,
            }
        }
        if parts.is_empty() {
            None
        } else if parts.len() == 1 {
            Some(parts.pop().unwrap())
        } else {
            Some(Node::And(parts))
        }
    }

    fn parse_primary(&mut self) -> Option<Node> {
        match self.next()? {
            Tok::LParen => {
                let inner = self.parse_expr()?;
                if matches!(self.peek(), Some(Tok::RParen)) {
                    self.pos += 1;
                }
                Some(inner)
            }
            Tok::LBrace => {
                // {a b c}  ->  a OR b OR c
                let mut parts: Vec<Node> = Vec::new();
                loop {
                    match self.peek() {
                        Some(Tok::RBrace) | None => break,
                        _ => {}
                    }
                    match self.parse_primary() {
                        Some(n) => parts.push(n),
                        None => {
                            self.pos += 1;
                        }
                    }
                }
                if matches!(self.peek(), Some(Tok::RBrace)) {
                    self.pos += 1;
                }
                if parts.is_empty() {
                    None
                } else if parts.len() == 1 {
                    Some(parts.pop().unwrap())
                } else {
                    Some(Node::Or(parts))
                }
            }
            Tok::Phrase(p) => Some(Node::Fts(quote_term(&p))),
            Tok::Word(w) => {
                if let Some(neg) = w.strip_prefix('-') {
                    if neg.is_empty() {
                        return None;
                    }
                    Some(Node::Fts(format!("NOT {}", quote_term(neg))))
                } else if let Some(pos) = w.strip_prefix('+') {
                    Some(Node::Fts(quote_term(pos)))
                } else {
                    Some(Node::Fts(quote_term(&w)))
                }
            }
            Tok::Op(key, value, neg) => operator_node(&key, &value, neg),
            Tok::Group(key, inner, neg) => {
                let mut sub = Parser::new(tokenize(&inner))?;
                let mut node = sub.parse_expr()?;
                node = apply_col(&key, &node);
                if neg {
                    node = Node::Not(Box::new(node));
                }
                Some(node)
            }
            Tok::Or | Tok::And | Tok::RParen | Tok::RBrace | Tok::Near(_) => None,
        }
    }
}

// ---------------------------------------------------------------- operators

/// Quote a term for FTS5, dropping syntax characters.
fn quote_term(t: &str) -> String {
    let t = t.trim().trim_matches('"');
    let mut out = String::with_capacity(t.len() + 2);
    out.push('"');
    for c in t.chars() {
        if c == '"' {
            out.push('"');
        } else if "*(){}^:-+".contains(c) {
            continue;
        } else {
            out.push(c);
        }
    }
    out.push('"');
    out
}

fn like(v: &str) -> String {
    format!("%{}%", v.replace('%', " ").replace('_', " "))
}


/// Sizes: 1000000, 10K, 10M, 1.5G, 2T (Gmail uses K/M/G).
/// `field LIKE %value%` for every value in `v`, ORed together, so that
/// `from:(alice bob)` means "from alice or from bob".
fn likes(fields: &[&str], v: &str) -> Cond {
    let v = v.trim();
    if v.is_empty() {
        return ("1".to_string(), Vec::new());
    }
    let mut args: Vec<String> = Vec::new();
    let parts: Vec<String> = fields
        .iter()
        .map(|f| {
            args.push(like(v));
            format!("{f} LIKE ?{}", args.len())
        })
        .collect();
    if parts.is_empty() {
        return ("1".to_string(), Vec::new());
    }
    (format!("({})", parts.join(" OR ")), args)
}


fn parse_size(v: &str) -> Option<i64> {
    let v = v.trim().to_ascii_lowercase();
    let (num, mult) = match v.bytes().last() {
        Some(b't') => (&v[..v.len() - 1], 1i64 << 40),
        Some(b'g') => (&v[..v.len() - 1], 1i64 << 30),
        Some(b'm') => (&v[..v.len() - 1], 1i64 << 20),
        Some(b'k') => (&v[..v.len() - 1], 1i64 << 10),
        Some(b'b') => (&v[..v.len() - 1], 1),
        _ => (&v[..], 1),
    };
    let num = num.trim();
    if num.is_empty() {
        return None;
    }
    if let Ok(n) = num.parse::<i64>() {
        return Some(n.saturating_mul(mult));
    }
    // decimals such as 1.5M
    if let Ok(f) = num.parse::<f64>() {
        return Some((f * mult as f64) as i64);
    }
    None
}

fn days_from_now(v: &str) -> Option<i64> {
    let v = v.trim().to_ascii_lowercase();
    let (num, unit) = v.split_at(v.len().saturating_sub(1));
    let n: i64 = num.trim().parse().ok()?;
    let days = match unit {
        "d" => n,
        "w" => n * 7,
        "m" => n * 30,
        "y" => n * 365,
        _ => return None,
    };
    Some(days * 86400)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let norm = s.replace('/', "-").replace('.', "-");
    let parts: Vec<&str> = norm.split('-').filter(|p| !p.is_empty()).collect();
    let (y, mo, d) = match parts.len() {
        1 => {
            // a bare year
            let y: i64 = parts[0].parse().ok()?;
            if !(1900..=2100).contains(&y) {
                return None;
            }
            (y, 1, 1)
        }
        2 => {
            let a: i64 = parts[0].parse().ok()?;
            let b: i64 = parts[1].parse().ok()?;
            // 2004-04 style
            (a, b, 1)
        }
        _ => {
            let a: i64 = parts[0].parse().ok()?;
            let b: i64 = parts[1].parse().ok()?;
            let c: i64 = parts[2].parse().ok()?;
            if a > 31 && b <= 12 && c <= 31 {
                (a, b, c) // year-month-day
            } else if c > 31 && a <= 12 && b <= 31 {
                (c, a, b) // month-day-year
            } else {
                return None;
            }
        }
    };
    if !(1900..=2100).contains(&y) || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    // Days from the epoch (Howard Hinnant's algorithm).
    let yy = if mo <= 2 { y - 1 } else { y };
    let era = if yy >= 0 { yy } else { yy - 399 } / 400;
    let yoe = yy - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146097 + doe - 719468) * 86400)
}

/// Star colours and label colours are not part of an mbox export; the closest
/// available truth is "is this message starred".
const STAR_COLOURS: [&str; 12] = [
    "yellow-star", "orange-star", "red-star", "purple-star", "blue-star", "green-star",
    "red-bang", "orange-guillemet", "yellow-bang", "green-check", "blue-info", "purple-question",
];


/// Translate one operator into SQL (or an FTS column filter).
fn operator_node(key: &str, value: &str, neg: bool) -> Option<Node> {
    let v = value.trim();
    let c: Cond = match key {
        "from" => {
            if v.eq_ignore_ascii_case("me") {
                ("(m.delivered_to LIKE ''owner'')".to_string(), vec![])
            } else {
                likes(&["m.from_email", "m.from_name", "m.sender"], v)
            }
        }
        "to" => {
            if v.eq_ignore_ascii_case("me") {
                ("(m.delivered_to LIKE ''owner'')".to_string(), vec![])
            } else {
                likes(&["m.to_addr", "m.cc"], v)
            }
        }
        "cc" => likes(&["m.cc"], v),
        "bcc" => likes(&["m.bcc"], v),
        "subject" => likes(&["m.subject"], v),
        "deliveredto" => likes(&["m.delivered_to"], v),
        "rfc822msgid" | "rfc822" | "msgid" => likes(&["m.message_id"], v),
        "list" => (
            "(m.headers LIKE '%list-%' AND m.headers LIKE ?1)".to_string(),
            vec![like(v)],
        ),
        "header" => {
            // header:Name  or  header:Name:Value
            let (name, val) = match v.split_once(':') {
                Some((a, b)) => (a.to_string(), Some(b.to_string())),
                None => (v.to_string(), None),
            };
            let pat = match &val {
                Some(x) => format!("%{}:%{}%", name.to_lowercase(), x.to_lowercase()),
                None => format!("%{}:%", name.to_lowercase()),
            };
            ("(m.headers LIKE ?1)".to_string(), vec![pat])
        }
        "filename" => (
            "EXISTS (SELECT 1 FROM json_each(m.att_json) a WHERE lower(a.value ->> '$.name') LIKE ?1)".to_string(),
            vec![like(v)],
        ),
        "size" => match parse_size(v) {
            Some(n) => ("(m.size = ?1)".to_string(), vec![n.to_string()]),
            None => ("0".to_string(), vec![]),
        },
        "larger" => match parse_size(v) {
            Some(n) => ("(m.size > ?1)".to_string(), vec![n.to_string()]),
            None => ("0".to_string(), vec![]),
        },
        "smaller" => match parse_size(v) {
            Some(n) => ("(m.size < ?1)".to_string(), vec![n.to_string()]),
            None => ("0".to_string(), vec![]),
        },
        "has" => {
            let f = v.to_ascii_lowercase();
            match f.as_str() {
                "attachment" | "attachments" => ("(m.att_count > 0)".to_string(), vec![]),
                "inline" | "image" | "images" => ("(m.marks LIKE '%,inline,%')".to_string(), vec![]),
                "userlabels" => ("(m.labels <> '')".to_string(), vec![]),
                "nouserlabels" => ("(m.labels = '')".to_string(), vec![]),
                other if STAR_COLOURS.contains(&other) => {
                    ("(m.labels LIKE '%,starred,%')".to_string(), vec![])
                }
                other if ["youtube", "drive", "document", "spreadsheet", "presentation"].contains(&other) => {
                    (format!("(m.marks LIKE '%,{other},%')"), vec![])
                }
                // Gmail finds nothing for criteria it cannot see.
                _ => ("0".to_string(), vec![]),
            }
        }
        "is" => {
            let f = v.to_ascii_lowercase();
            match f.as_str() {
                "unread" => (
                    "NOT EXISTS (SELECT 1 FROM read_state r WHERE r.msg_id = m.id)".to_string(),
                    vec![],
                ),
                "read" => ("EXISTS (SELECT 1 FROM read_state r WHERE r.msg_id = m.id)".to_string(), vec![]),
                "starred" => ("(m.labels LIKE '%,starred,%')".to_string(), vec![]),
                "important" => ("(m.labels LIKE '%,important,%')".to_string(), vec![]),
                "draft" | "drafts" => ("(m.labels LIKE '%,draft,%')".to_string(), vec![]),
                "muted" => ("(m.labels LIKE '%,muted,%')".to_string(), vec![]),
                "snoozed" => ("(m.labels LIKE '%,snoozed,%')".to_string(), vec![]),
                "sent" => ("(m.labels LIKE '%,sent,%')".to_string(), vec![]),
                "inbox" => ("(m.labels LIKE '%,inbox,%')".to_string(), vec![]),
                _ => ("0".to_string(), vec![]),
            }
        }
        "in" => {
            let f = v.to_ascii_lowercase();
            match f.as_str() {
                "anywhere" | "all" => ("1".to_string(), vec![]),
                "archive" | "archived" => ("(m.labels LIKE '%,archived,%')".to_string(), vec![]),
                "snoozed" => ("(m.labels LIKE '%,snoozed,%')".to_string(), vec![]),
                "chats" | "chat" => ("(m.labels LIKE '%,chat,%')".to_string(), vec![]),
                other => (format!("(m.labels LIKE '%,{other},%')"), vec![]),
            }
        }
        "label" | "category" => likes(&["m.labels"], &v.to_ascii_lowercase()),
        "newer" | "after" => match parse_date(v) {
            Some(ts) => ("(m.date_ts >= ?1)".to_string(), vec![ts.to_string()]),
            None => ("0".to_string(), vec![]),
        },
        "older" | "before" => match parse_date(v) {
            Some(ts) => ("(m.date_ts < ?1)".to_string(), vec![ts.to_string()]),
            None => ("0".to_string(), vec![]),
        },
        "newer_than" => match days_from_now(v) {
            Some(d) => ("(m.date_ts > ?1)".to_string(), vec![(now() - d).to_string()]),
            None => ("0".to_string(), vec![]),
        },
        "older_than" => match days_from_now(v) {
            Some(d) => ("(m.date_ts < ?1)".to_string(), vec![(now() - d).to_string()]),
            None => ("0".to_string(), vec![]),
        },
        // Operators that filter whole columns are handed to the text index.
        "subject_text" => return Some(Node::Fts(format!("subject : {}", quote_term(v)))),
        _ => return None,
    };
    let (sql, args) = c;
    let sql = if neg { format!("NOT ({sql})") } else { sql };
    Some(Node::Sql((sql, args)))
}

// ---------------------------------------------------------------- rendering

/// The message columns each address/label operator searches.
fn fields_for(key: &str) -> Option<&'static [&'static str]> {
    Some(match key {
        "from" => &["m.from_email", "m.from_name", "m.sender"],
        "to" => &["m.to_addr", "m.cc"],
        "cc" => &["m.cc"],
        "bcc" => &["m.bcc"],
        "subject" => &["m.subject"],
        "deliveredto" | "delivered-to" => &["m.delivered_to"],
        "rfc822msgid" | "rfc822" | "msgid" => &["m.message_id"],
        "label" | "category" => &["m.labels"],
        "filename" => &[],
        "header" => &["m.headers"],
        _ => return None,
    })
}

/// Apply an operator to the sub-expression inside `key:( ... )`: the free text
/// becomes a match on that operator's field, while nested operators and
/// OR/AND keep working, e.g. `subject:(invoice OR payment)`.
fn apply_col(key: &str, node: &Node) -> Node {
    let fields = match fields_for(key) {
        Some(f) => f,
        None => return node.clone(),
    };
    match node {
        Node::Fts(text) => {
            let term = text.trim().trim_matches('"').to_string();
            if fields.is_empty() {
                // filename:(...)  -- search attachment names
                let mut args = Vec::new();
                let sql = format!(
                    "EXISTS (SELECT 1 FROM json_each(m.att_json) a WHERE lower(a.value ->> '$.name') LIKE ?{})",
                    args.len() + 1
                );
                args.push(like(&term));
                Node::Sql((sql, args))
            } else {
                let mut args = Vec::new();
                let parts: Vec<String> = fields
                    .iter()
                    .map(|f| {
                        args.push(like(&term));
                        format!("{f} LIKE ?{}", args.len())
                    })
                    .collect();
                Node::Sql((format!("({})", parts.join(" OR ")), args))
            }
        }
        Node::Not(inner) => Node::Not(Box::new(apply_col(key, inner))),
        Node::And(kids) => Node::And(kids.iter().map(|k| apply_col(key, k)).collect()),
        Node::Or(kids) => Node::Or(kids.iter().map(|k| apply_col(key, k)).collect()),
        other => other.clone(),
    }
}

/// Shift `?k` placeholders in `sql` so they start at `base` (1-based).
fn abs_placeholders(sql: &str, base: usize) -> String {
    let b: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == '?' {
            let mut j = i + 1;
            let mut digits = String::new();
            while j < b.len() && b[j].is_ascii_digit() {
                digits.push(b[j]);
                j += 1;
            }
            if !digits.is_empty() {
                let n: usize = digits.parse().unwrap_or(1);
                out.push_str(&format!("?{}", base + n.saturating_sub(1)));
                i = j;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Render a node as a boolean SQL expression, appending bound arguments.
/// Free text becomes a subquery against the FTS index, so AND/OR nesting
/// works exactly the way Gmail nests it.
fn render(node: &Node, args: &mut Vec<String>) -> String {
    match node {
        Node::Fts(expr) => {
            args.push(expr.clone());
            format!(
                "m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?{})",
                args.len()
            )
        }
        Node::Sql((sql, a)) => {
            let base = args.len() + 1;
            for x in a {
                args.push(x.clone());
            }
            format!("({})", abs_placeholders(sql, base))
        }
        Node::Not(inner) => format!("NOT ({})", render(inner, args)),
        Node::And(kids) => {
            let parts: Vec<String> = kids.iter().map(|k| render(k, args)).collect();
            format!("({})", parts.join(" AND "))
        }
        Node::Or(kids) => {
            let parts: Vec<String> = kids.iter().map(|k| render(k, args)).collect();
            format!("({})", parts.join(" OR "))
        }
    }
}

/// Build the search plan for a query string.  `owner` is the mailbox owner,
/// used by from:me / to:me.
pub fn plan(q: &str, owner: &str) -> Plan {
    let toks = tokenize(q);
    let mut p = match Parser::new(toks) {
        Some(p) => p,
        None => return Plan { sql: String::new(), args: Vec::new() },
    };
    let node = match p.parse_expr() {
        Some(n) => n,
        None => return Plan { sql: String::new(), args: Vec::new() },
    };
    let mut args: Vec<String> = Vec::new();
    let mut sql = render(&node, &mut args);
    if q.to_ascii_lowercase().contains(":me") {
        let o = owner.to_ascii_lowercase();
        if o.is_empty() {
            // unknown account: from:me can only match nothing
            sql = sql.replace("''owner''", "'__nobody__'");
        } else {
            sql = sql.replace("''owner''", &format!("'{}'", like(&o).replace('\'', "''")));
        }
    }
    Plan { sql, args }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql(q: &str) -> String {
        plan(q, "me@example.com").sql
    }

    #[test]
    fn address_operator_becomes_column_filter() {
        let s = sql("from:alice");
        assert!(s.contains("m.from_email LIKE"), "{s}");
        // one bound pattern per field the operator searches
        assert_eq!(plan("from:alice", "").args, vec!["%alice%"; 3]);
    }

    #[test]
    fn me_uses_the_owner_address() {
        let p = plan("to:me", "me@example.com");
        assert!(p.sql.contains("'%me@example.com%'"), "{}", p.sql);
    }

    #[test]
    fn free_text_goes_to_the_fts_index() {
        let p = plan("dinner movie", "");
        assert!(p.sql.contains("messages_fts MATCH"), "{}", p.sql);
        assert!(p.args.iter().any(|a| a.contains("NEAR") || a.contains("dinner")), "{:?}", p.args);
    }

    #[test]
    fn braces_are_an_or_group() {
        assert!(sql("{a b}").contains(" OR "), "{}", sql("{a b}"));
    }

    #[test]
    fn or_is_not_swallowed_by_and() {
        let s = sql("from:a OR from:b");
        assert!(s.contains(" OR "), "{s}");
        assert!(!s.contains(" AND "), "{s}");
    }

    #[test]
    fn juxtaposition_means_and() {
        let s = sql("from:a has:attachment");
        assert!(s.contains(" AND "), "{s}");
        assert!(s.contains("att_count > 0"), "{s}");
    }

    #[test]
    fn operators_nest_inside_parentheses() {
        let s = sql("subject:(invoice OR payment) has:attachment");
        assert!(s.contains("m.subject LIKE"), "{s}");
        assert!(s.contains(" OR "), "{s}");
        assert!(s.contains(" AND "), "{s}");
    }

    #[test]
    fn negation_of_an_operator() {
        let s = sql("-is:unread");
        assert!(s.contains("NOT ("), "{s}");
        let s2 = sql("-from:alice");
        assert!(s2.contains("NOT ("), "{s2}");
    }

    #[test]
    fn quoted_operator_values_stay_whole() {
        let p = plan("label:\"category personal\"", "");
        assert_eq!(p.args, vec!["%category personal%".to_string()], "{:?}", p.args);
    }

    #[test]
    fn sizes_and_relative_dates() {
        assert_eq!(parse_size("10M"), Some(10 * 1024 * 1024));
        assert_eq!(parse_size("1.5G"), Some((1.5f64 * (1i64 << 30) as f64) as i64));
        assert_eq!(days_from_now("30d"), Some(30 * 86400));
        assert_eq!(days_from_now("1y"), Some(365 * 86400));
        assert_eq!(parse_size("abc"), None);
    }

    #[test]
    fn dates_in_both_orders() {
        assert_eq!(parse_date("2024-01-31"), parse_date("01/31/2024"));
        assert!(parse_date("not a date").is_none());
    }
}
