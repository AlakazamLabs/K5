//! `k2 db query`'s answers: the table a person reads, JSON with typed
//! values, and CSV. One place makes them, so both CLIs print the same.

use postgres_protocol::Oid;

use super::wire::{text, Row};

/// A table's cell (and a column's name) is cut past this many characters.
pub const CELL_MAX: usize = 60;

/// A result column with its type's name and what its values are in JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Unique in the result: a second `id` is `id_2`.
    pub name: String,
    /// As Postgres writes it: `bigint`, `numeric(10,2)`, `text[]`.
    pub type_name: String,
    pub kind: Kind,
}

/// How a type's text becomes JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Number,
    Bool,
    Json,
    Text,
}

/// What a list's elements are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    One(Kind),
    List(Kind),
}

pub fn kind_of(oid: Oid) -> Kind {
    match oid {
        // int8, int2, int4, oid, float4, float8, numeric
        20 | 21 | 23 | 26 | 700 | 701 | 1700 => Kind::Number,
        16 => Kind::Bool,
        114 | 3802 => Kind::Json,
        _ => Kind::Text,
    }
}

/// The names a result's columns get: a repeated one is numbered.
pub fn unique_names(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for n in names {
        let mut name = n.clone();
        let mut i = 2;
        while out.contains(&name) || (name != *n && names.contains(&name)) {
            name = format!("{n}_{i}");
            i += 1;
        }
        out.push(name);
    }
    out
}

// ── JSON ─────────────────────────────────────────────────────────────

pub fn json_string(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// Is `s` a JSON number as it stands? (Postgres's `NaN` and `Infinity`
/// aren't.) However long: the digits are passed on, never read.
fn is_json_number(s: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let s = s.strip_prefix('-').unwrap_or(s);
    let (mantissa, exponent) = s.split_once(['e', 'E']).map_or((s, None), |(m, e)| (m, Some(e)));
    let (whole, fraction) = mantissa.split_once('.').map_or((mantissa, None), |(w, f)| (w, Some(f)));
    digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
}

/// Postgres's `json` text as it is, without the line breaks and spaces
/// between its tokens, so an answer stays one line. Numbers keep every digit.
fn json_compact(s: &str) -> String {
    let (mut out, mut in_string, mut escaped) = (String::with_capacity(s.len()), false, false);
    for c in s.chars() {
        if in_string {
            out.push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
        } else if !c.is_ascii_whitespace() {
            in_string = c == '"';
            out.push(c);
        }
    }
    out
}

fn scalar_json(s: &str, kind: Kind) -> String {
    match kind {
        Kind::Number if is_json_number(s) => s.to_string(),
        Kind::Bool if s == "t" => "true".into(),
        Kind::Bool if s == "f" => "false".into(),
        Kind::Json => json_compact(s),
        _ => json_string(s),
    }
}

/// A list as Postgres writes one (`{1,NULL,"a,b"}`, nested too), as JSON.
/// `None`: not that form (a list with its own bounds, `[0:1]={…}`).
fn list_json(s: &str, kind: Kind) -> Option<String> {
    let mut it = s.chars().peekable();
    if it.next()? != '{' {
        return None;
    }
    let mut out = String::from("[");
    let mut depth = 1;
    // After `{` or `,` an element; after an element `,` or `}`.
    while depth > 0 {
        match *it.peek()? {
            '{' => {
                it.next();
                depth += 1;
                out.push('[');
            }
            '}' => {
                it.next();
                depth -= 1;
                out.push(']');
            }
            ',' => {
                it.next();
                out.push(',');
            }
            '"' => {
                it.next();
                let mut v = String::new();
                loop {
                    match it.next()? {
                        '"' => break,
                        '\\' => v.push(it.next()?),
                        c => v.push(c),
                    }
                }
                out.push_str(&scalar_json(&v, kind));
            }
            _ => {
                let mut v = String::new();
                while let Some(c) = it.next_if(|c| !matches!(c, ',' | '}')) {
                    v.push(c);
                }
                out.push_str(&if v == "NULL" { "null".to_string() } else { scalar_json(&v, kind) });
            }
        }
    }
    it.next().is_none().then_some(out)
}

pub fn value_json(v: Option<&str>, shape: Shape) -> String {
    match (v, shape) {
        (None, _) => "null".into(),
        (Some(s), Shape::One(k)) => scalar_json(s, k),
        (Some(s), Shape::List(k)) => list_json(s, k).unwrap_or_else(|| json_string(s)),
    }
}

pub fn columns_json(cols: &[Column]) -> String {
    let each: Vec<String> = cols.iter().map(|c| format!("{{\"name\":{},\"type\":{}}}", json_string(&c.name), json_string(&c.type_name))).collect();
    format!("[{}]", each.join(","))
}

pub fn rows_json(cols: &[Column], shapes: &[Shape], rows: &[Row]) -> String {
    let keys: Vec<String> = cols.iter().map(|c| json_string(&c.name)).collect();
    let mut out = String::from("[");
    for (n, r) in rows.iter().enumerate() {
        out.push_str(if n == 0 { "{" } else { ",{" });
        for (i, v) in r.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let v = v.as_ref().map(|b| text(b));
            out.push_str(&keys[i]);
            out.push(':');
            out.push_str(&value_json(v.as_deref(), shapes[i]));
        }
        out.push('}');
    }
    out.push(']');
    out
}

/// How long a value is in JSON, its escapes counted.
pub fn json_len(b: &[u8]) -> usize {
    b.iter().map(|c| if *c < 0x20 { 6 } else { 1 + usize::from(matches!(c, b'"' | b'\\')) }).sum()
}

/// How long a value is in CSV, its doubled quotes counted.
pub fn csv_len(b: &[u8]) -> usize {
    b.len() + b.iter().filter(|c| **c == b'"').count()
}

// ── CSV ──────────────────────────────────────────────────────────────

fn csv_field(v: Option<&str>) -> String {
    match v {
        None => String::new(),
        Some(s) if s.is_empty() || s.contains([',', '"', '\n', '\r']) || s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) => {
            format!("\"{}\"", s.replace('"', "\"\""))
        }
        Some(s) => s.to_string(),
    }
}

pub fn csv(cols: &[Column], rows: &[Row]) -> String {
    let mut out = cols.iter().map(|c| csv_field(Some(&c.name))).collect::<Vec<_>>().join(",");
    out.push('\n');
    for r in rows {
        out.push_str(&r.iter().map(|v| csv_field(v.as_ref().map(|b| text(b)).as_deref())).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

// ── the table ────────────────────────────────────────────────────────

/// A value on one line of a table: line breaks and control characters
/// written out (a value can't move the cursor or recolour a terminal), cut
/// past [`CELL_MAX`].
pub fn cell(s: &str) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in s.chars() {
        let shown = match c {
            '\n' => "\\n".to_string(),
            '\r' => "\\r".to_string(),
            '\t' => "\\t".to_string(),
            c if c.is_control() => format!("\\x{:02x}", c as u32),
            // Marks that reorder the text around them.
            c if reorders(c) => format!("\\u{:04x}", c as u32),
            c => c.to_string(),
        };
        n += shown.chars().count();
        if n > CELL_MAX {
            while out.chars().count() >= CELL_MAX {
                out.pop();
            }
            out.push('…');
            return out;
        }
        out.push_str(&shown);
    }
    out
}

/// Lines of the server's (a plan) for a terminal: no control characters but
/// the line's end.
pub fn lines(s: &str) -> String {
    s.chars().filter(|c| *c == '\n' || !(c.is_control() || reorders(*c))).collect()
}

/// Marks that reorder the text around them.
pub fn reorders(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub fn table(cols: &[Column], shapes: &[Shape], rows: &[Row]) -> String {
    let head: Vec<String> = cols.iter().map(|c| cell(&c.name)).collect();
    let body: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|v| v.as_ref().map_or("NULL".to_string(), |b| cell(&text(b)))).collect()).collect();
    let wide = |s: &str| s.chars().count();
    let widths: Vec<usize> = (0..cols.len()).map(|i| body.iter().map(|r| wide(&r[i])).chain([wide(&head[i])]).max().unwrap_or(0)).collect();
    let line = |cells: &[String], right: bool| {
        let mut l = String::new();
        for (i, c) in cells.iter().enumerate() {
            let pad = " ".repeat(widths[i].saturating_sub(wide(c)));
            l.push_str(if i == 0 { " " } else { " | " });
            if right && shapes[i] == Shape::One(Kind::Number) {
                l.push_str(&pad);
                l.push_str(c);
            } else {
                l.push_str(c);
                l.push_str(&pad);
            }
        }
        l.truncate(l.trim_end().len());
        l.push('\n');
        l
    };
    let mut out = line(&head, false);
    out.push_str(&widths.iter().map(|w| "-".repeat(w + 2)).collect::<Vec<_>>().join("+"));
    out.push('\n');
    for r in &body {
        out.push_str(&line(r, true));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    fn col(name: &str, oid: Oid) -> Column {
        Column { name: name.into(), type_name: "t".into(), kind: kind_of(oid) }
    }

    fn row(v: &[Option<&str>]) -> Row {
        v.iter().map(|x| x.map(|s| Bytes::copy_from_slice(s.as_bytes()))).collect()
    }

    #[test]
    fn a_plan_keeps_its_lines_and_loses_what_steers_a_terminal() {
        assert_eq!(super::lines("Seq Scan\n  Filter: (x = '\u{1b}[31m\u{202e}red\u{2069}')"), "Seq Scan\n  Filter: (x = '[31mred')");
    }

    #[test]
    fn repeated_names_are_numbered_and_never_meet_another() {
        let n = |v: &[&str]| unique_names(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(n(&["id", "name", "id", "id"]), ["id", "name", "id_2", "id_3"]);
        assert_eq!(n(&["id", "id", "id_2"]), ["id", "id_3", "id_2"], "a real id_2 keeps its name");
    }

    #[test]
    fn values_keep_their_type_and_every_digit() {
        let one = |s: &str, oid| value_json(Some(s), Shape::One(kind_of(oid)));
        assert_eq!(one("9223372036854775807", 20), "9223372036854775807");
        assert_eq!(one("12345678901234567890.1234567890", 1700), "12345678901234567890.1234567890");
        assert_eq!(one("1e+20", 701), "1e+20");
        for odd in ["NaN", "Infinity", "-Infinity"] {
            assert_eq!(one(odd, 1700), format!("\"{odd}\""), "no JSON number");
        }
        assert_eq!((one("t", 16), one("f", 16)), ("true".into(), "false".into()));
        assert_eq!(one("{\"a\": [1.50,\n  \"x \\\" y\"]}", 114), "{\"a\":[1.50,\"x \\\" y\"]}", "json as it is, on one line");
        assert_eq!(one("007", 25), "\"007\"", "text that looks like a number stays text");
        assert_eq!(value_json(None, Shape::One(Kind::Json)), "null");
    }

    #[test]
    fn lists_become_json_lists() {
        let l = |s: &str, k| value_json(Some(s), Shape::List(k));
        assert_eq!(l("{1,NULL,3}", Kind::Number), "[1,null,3]");
        assert_eq!(l("{}", Kind::Text), "[]");
        assert_eq!(l(r#"{a,"b,c","NULL","q\"\\",""}"#, Kind::Text), r#"["a","b,c","NULL","q\"\\",""]"#);
        assert_eq!(l("{{1,2},{3,4}}", Kind::Number), "[[1,2],[3,4]]");
        assert_eq!(l("{t,f}", Kind::Bool), "[true,false]");
        assert_eq!(l("[0:1]={1,2}", Kind::Number), "\"[0:1]={1,2}\"", "its own bounds: the text");
        assert_eq!(l("1 2 3", Kind::Number), "\"1 2 3\"");
        assert_eq!(l("{1,2", Kind::Number), "\"{1,2\"");
    }

    #[test]
    fn rows_are_objects_in_the_columns_order() {
        let cols = [col("id", 20), col("e\"mail", 25)];
        let shapes = [Shape::One(Kind::Number), Shape::One(Kind::Text)];
        let j = rows_json(&cols, &shapes, &[row(&[Some("1"), Some("a\u{1b}b")]), row(&[Some("2"), None])]);
        assert_eq!(j, r#"[{"id":1,"e\"mail":"a\u001bb"},{"id":2,"e\"mail":null}]"#);
        assert!(serde_json::from_str::<serde_json::Value>(&j).is_ok());
        assert_eq!(columns_json(&cols[..1]), r#"[{"name":"id","type":"t"}]"#);
    }

    #[test]
    fn csv_tells_null_from_empty_text() {
        let cols = [col("a", 25), col("b,c", 25)];
        let got = csv(&cols, &[row(&[None, Some("")]), row(&[Some("x \"y\"\nz"), Some("plain")])]);
        assert_eq!(got, "a,\"b,c\"\n,\"\"\n\"x \"\"y\"\"\nz\",plain\n");
    }

    #[test]
    fn a_table_lines_up_and_shows_no_raw_control_character() {
        let cols = [col("id", 20), col("email", 25)];
        let shapes = [Shape::One(Kind::Number), Shape::One(Kind::Text)];
        let got = table(&cols, &shapes, &[row(&[Some("7"), Some("a@example.com")]), row(&[Some("100"), None]), row(&[Some("8"), Some("x\ny\u{1b}[31m")])]);
        assert_eq!(got, " id  | email\n-----+---------------\n   7 | a@example.com\n 100 | NULL\n   8 | x\\ny\\x1b[31m\n");
        let long = cell(&"é".repeat(200));
        assert_eq!((long.chars().count(), long.ends_with('…')), (CELL_MAX, true));
        assert_eq!(cell(&"é".repeat(CELL_MAX)), "é".repeat(CELL_MAX), "exactly as wide is whole");
        assert_eq!(cell("a\u{202e}b"), "a\\u202eb");
    }
}
