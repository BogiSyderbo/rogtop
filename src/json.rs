//! Minimal zero-dependency JSON writer (for `rogtop now --json`) and
//! extractor (for `journalctl -o json`).

use std::fmt::Write as _;

pub struct JsonWriter {
    pub buf: String,
    indent: usize,
    need_comma: Vec<bool>,
}

impl JsonWriter {
    pub fn new() -> Self {
        JsonWriter {
            buf: String::with_capacity(4096),
            indent: 0,
            need_comma: Vec::new(),
        }
    }

    fn before_item(&mut self) {
        if let Some(c) = self.need_comma.last_mut() {
            if *c {
                self.buf.push_str(",\n");
            } else {
                self.buf.push('\n');
                *c = true;
            }
            for _ in 0..self.indent {
                self.buf.push_str("  ");
            }
        }
    }

    pub fn obj_begin(&mut self) {
        self.buf.push('{');
        self.indent += 1;
        self.need_comma.push(false);
    }

    pub fn obj_end(&mut self) {
        self.indent -= 1;
        let had = self.need_comma.pop().unwrap_or(false);
        if had {
            self.buf.push('\n');
            for _ in 0..self.indent {
                self.buf.push_str("  ");
            }
        }
        self.buf.push('}');
    }

    pub fn arr_begin(&mut self) {
        self.buf.push('[');
        self.indent += 1;
        self.need_comma.push(false);
    }

    pub fn arr_end(&mut self) {
        self.indent -= 1;
        let had = self.need_comma.pop().unwrap_or(false);
        if had {
            self.buf.push('\n');
            for _ in 0..self.indent {
                self.buf.push_str("  ");
            }
        }
        self.buf.push(']');
    }

    pub fn key(&mut self, k: &str) {
        self.before_item();
        self.write_str_raw(k);
        self.buf.push_str(": ");
    }

    pub fn elem_obj_begin(&mut self) {
        self.before_item();
        self.obj_begin();
    }

    pub fn elem_arr_begin(&mut self) {
        self.before_item();
        self.arr_begin();
    }

    pub fn elem_str(&mut self, s: &str) {
        self.before_item();
        self.write_str_raw(s);
    }

    pub fn elem_u64(&mut self, v: u64) {
        self.before_item();
        let _ = write!(self.buf, "{v}");
    }

    pub fn elem_f64(&mut self, v: f64) {
        self.before_item();
        self.write_f64_raw(v);
    }

    pub fn elem_opt_f64(&mut self, v: Option<f64>) {
        self.before_item();
        match v {
            Some(x) => self.write_f64_raw(x),
            None => self.buf.push_str("null"),
        }
    }

    pub fn write_str_raw(&mut self, s: &str) {
        self.buf.push('"');
        for ch in s.chars() {
            match ch {
                '"' => self.buf.push_str("\\\""),
                '\\' => self.buf.push_str("\\\\"),
                '\n' => self.buf.push_str("\\n"),
                '\r' => self.buf.push_str("\\r"),
                '\t' => self.buf.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(self.buf, "\\u{:04x}", c as u32);
                }
                c => self.buf.push(c),
            }
        }
        self.buf.push('"');
    }

    pub fn write_f64_raw(&mut self, v: f64) {
        if v.is_finite() {
            let _ = write!(self.buf, "{v}");
        } else {
            self.buf.push_str("null");
        }
    }

    pub fn kv_str(&mut self, k: &str, v: &str) {
        self.key(k);
        self.write_str_raw(v);
    }

    pub fn kv_opt_str(&mut self, k: &str, v: Option<&str>) {
        self.key(k);
        match v {
            Some(s) => self.write_str_raw(s),
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_opt_path(&mut self, k: &str, v: Option<&std::path::Path>) {
        self.key(k);
        match v {
            Some(p) => self.write_str_raw(&p.to_string_lossy()),
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_i64(&mut self, k: &str, v: i64) {
        self.key(k);
        let _ = write!(self.buf, "{v}");
    }

    pub fn kv_opt_i64(&mut self, k: &str, v: Option<i64>) {
        self.key(k);
        match v {
            Some(x) => {
                let _ = write!(self.buf, "{x}");
            }
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_u64(&mut self, k: &str, v: u64) {
        self.key(k);
        let _ = write!(self.buf, "{v}");
    }

    pub fn kv_opt_u64(&mut self, k: &str, v: Option<u64>) {
        self.key(k);
        match v {
            Some(x) => {
                let _ = write!(self.buf, "{x}");
            }
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_u32(&mut self, k: &str, v: u32) {
        self.key(k);
        let _ = write!(self.buf, "{v}");
    }

    pub fn kv_opt_u32(&mut self, k: &str, v: Option<u32>) {
        self.key(k);
        match v {
            Some(x) => {
                let _ = write!(self.buf, "{x}");
            }
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_opt_u16(&mut self, k: &str, v: Option<u16>) {
        self.key(k);
        match v {
            Some(x) => {
                let _ = write!(self.buf, "{x}");
            }
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_bool(&mut self, k: &str, v: bool) {
        self.key(k);
        self.buf.push_str(if v { "true" } else { "false" });
    }

    pub fn kv_opt_bool(&mut self, k: &str, v: Option<bool>) {
        self.key(k);
        match v {
            Some(true) => self.buf.push_str("true"),
            Some(false) => self.buf.push_str("false"),
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_f64(&mut self, k: &str, v: f64) {
        self.key(k);
        self.write_f64_raw(v);
    }

    pub fn kv_opt_f64(&mut self, k: &str, v: Option<f64>) {
        self.key(k);
        match v {
            Some(x) => self.write_f64_raw(x),
            None => self.buf.push_str("null"),
        }
    }

    pub fn kv_null(&mut self, k: &str) {
        self.key(k);
        self.buf.push_str("null");
    }
}

// ──────────────────────── minimal JSON scanner ────────────────────────

struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scanner<'a> {
    fn new(s: &'a str) -> Self {
        Scanner {
            b: s.as_bytes(),
            i: 0,
        }
    }

    fn ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.b.get(self.i).copied()
    }

    fn eat(&mut self, ch: u8) -> bool {
        if self.peek() == Some(ch) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn parse_str(&mut self) -> Option<String> {
        if !self.eat(b'"') {
            return None;
        }
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Some(out),
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'u' => {
                            let hex = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
                            self.i += 4;
                            let code = u32::from_str_radix(hex, 16).ok()?;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                        }
                        other => out.push(other as char),
                    }
                }
                _ => {
                    // Copy UTF-8 chunk up to next quote or backslash
                    let start = self.i - 1;
                    while self.i < self.b.len() && self.b[self.i] != b'"' && self.b[self.i] != b'\\'
                    {
                        self.i += 1;
                    }
                    out.push_str(&String::from_utf8_lossy(&self.b[start..self.i]));
                }
            }
        }
        None
    }

    fn parse_i64(&mut self) -> Option<i64> {
        self.ws();
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        let d0 = self.i;
        while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
            self.i += 1;
        }
        if self.i == d0 {
            return None;
        }
        std::str::from_utf8(&self.b[start..self.i])
            .ok()?
            .parse()
            .ok()
    }

    /// Parse string or journalctl byte-array `[65, 66, ...]` into a String.
    fn parse_str_or_bytes(&mut self) -> Option<String> {
        match self.peek()? {
            b'"' => self.parse_str(),
            b'[' => {
                self.i += 1;
                let mut bytes = Vec::new();
                while !self.eat(b']') {
                    let n = self.parse_i64()?;
                    bytes.push(n as u8);
                    let _ = self.eat(b',');
                }
                Some(String::from_utf8_lossy(&bytes).into_owned())
            }
            _ => {
                self.skip_val();
                None
            }
        }
    }

    fn skip_val(&mut self) {
        let Some(c) = self.peek() else { return };
        match c {
            b'"' => {
                let _ = self.parse_str();
            }
            b'{' => {
                self.i += 1;
                while !self.eat(b'}') && self.i < self.b.len() {
                    let _ = self.parse_str();
                    let _ = self.eat(b':');
                    self.skip_val();
                    let _ = self.eat(b',');
                }
            }
            b'[' => {
                self.i += 1;
                while !self.eat(b']') && self.i < self.b.len() {
                    self.skip_val();
                    let _ = self.eat(b',');
                }
            }
            _ => {
                while self.i < self.b.len()
                    && !matches!(
                        self.b[self.i],
                        b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t'
                    )
                {
                    self.i += 1;
                }
            }
        }
    }
}

/// Parse `journalctl --list-boots -o json` array.
pub fn parse_boot_list(txt: &str) -> Result<Vec<(i64, String, f64, f64)>, String> {
    let mut sc = Scanner::new(txt);
    if !sc.eat(b'[') {
        return Err("expected JSON array from journalctl --list-boots".into());
    }
    let mut out = Vec::new();
    while !sc.eat(b']') {
        if !sc.eat(b'{') {
            return Err("expected boot object in journalctl JSON".into());
        }
        let (mut idx, mut id, mut first, mut last) = (None, None, None, None);
        while !sc.eat(b'}') {
            let k = sc.parse_str().ok_or("bad key in journalctl JSON")?;
            if !sc.eat(b':') {
                return Err("expected ':' in journalctl JSON".into());
            }
            match k.as_str() {
                "index" => idx = sc.parse_i64(),
                "boot_id" => id = sc.parse_str(),
                "first_entry" => first = sc.parse_i64(),
                "last_entry" => last = sc.parse_i64(),
                _ => sc.skip_val(),
            }
            let _ = sc.eat(b',');
        }
        if let (Some(i), Some(b), Some(f), Some(l)) = (idx, id, first, last) {
            out.push((i, b, f as f64 / 1e6, l as f64 / 1e6));
        }
        let _ = sc.eat(b',');
    }
    Ok(out)
}

/// Parse one NDJSON line from `journalctl -o json` -> `(boot_id, ts_s, message)`.
pub fn parse_journal_entry(line: &str) -> Option<(String, f64, String)> {
    let mut sc = Scanner::new(line);
    if !sc.eat(b'{') {
        return None;
    }
    let (mut boot_id, mut ts_us, mut msg) = (None, None, None);
    while !sc.eat(b'}') && sc.i < sc.b.len() {
        let k = sc.parse_str()?;
        if !sc.eat(b':') {
            return None;
        }
        match k.as_str() {
            "_BOOT_ID" => boot_id = sc.parse_str(),
            "__REALTIME_TIMESTAMP" => {
                ts_us = match sc.peek() {
                    Some(b'"') => sc.parse_str().and_then(|s| s.parse::<i64>().ok()),
                    _ => sc.parse_i64(),
                };
            }
            "MESSAGE" => msg = sc.parse_str_or_bytes(),
            _ => sc.skip_val(),
        }
        let _ = sc.eat(b',');
    }
    Some((boot_id?, ts_us? as f64 / 1e6, msg?))
}
