//! The deterministic check engine every witness runs (check spec v1).
//!
//! Given the raw response (status, content type, body bytes) and a `WebCheck`,
//! it returns exactly one result: HOLDS, DOES_NOT_HOLD, MALFORMED or
//! FETCH_FAILED, plus the value it found. Nothing here guesses: anything the
//! check can't read unambiguously is MALFORMED, never YES.
//!
//! - Text is decoded from the declared charset (UTF-8 by default; a UTF-8 BOM is
//!   stripped; invalid bytes are MALFORMED) and normalised to Unicode NFC.
//! - "visible" text: script/style/noscript/template/head content removed, tags
//!   removed (block tags become spaces), entities decoded, whitespace collapsed.
//! - JSON is parsed strictly (RFC 8259): no comments, no trailing commas, no
//!   JSONP, no NaN/Infinity, and an object with a duplicate key is MALFORMED.
//!   Numbers are kept as their exact decimal text, never as floating point.

use unicode_normalization::UnicodeNormalization;

use crate::state_web::{web_result, Cmp, JsonSelect, JsonTest, WebCheck};

pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// The most bytes of the found value a statement carries (the on-chain limit).
pub const MAX_EXTRACTED_BYTES: usize = 64;
/// Exponents beyond this make a number unreadable (MALFORMED), never equal.
const MAX_EXPONENT: i64 = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub result: u8,
    pub extracted: String,
    /// Why it was MALFORMED or FETCH_FAILED (not signed; for people).
    pub reason: String,
}

fn out(result: u8, extracted: impl Into<String>, reason: impl Into<String>) -> Outcome {
    Outcome { result, extracted: clip(&extracted.into()), reason: reason.into() }
}

fn clip(s: &str) -> String {
    // At most MAX_EXTRACTED_BYTES bytes, on a character boundary.
    let mut end = s.len().min(MAX_EXTRACTED_BYTES);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Apply `check` to a response.
pub fn evaluate(check: &WebCheck, status: u16, content_type: Option<&str>, body: &[u8]) -> Outcome {
    if !(200..300).contains(&status) {
        return out(web_result::FETCH_FAILED, "", format!("HTTP status {status}"));
    }
    if body.len() > MAX_BODY_BYTES {
        return out(web_result::FETCH_FAILED, "", "response larger than 2 MB");
    }
    let text = match decode(content_type, body) {
        Ok(t) => t,
        Err(e) => return out(web_result::MALFORMED, "", e),
    };
    match check {
        WebCheck::TextContains { text: needle, marker, visible, case_insensitive } => {
            let hay = if *visible { visible_text(&text) } else { text };
            let norm = |t: &str| -> String {
                let t: String = t.nfc().collect();
                if *case_insensitive { t.to_lowercase() } else { t }
            };
            let needle_n: String = needle.nfc().collect();
            let h = norm(&hay);
            // Without the marker this isn't the page the market names (an
            // error or bot-check page, say): unreadable, never "not there".
            if !h.contains(&norm(marker)) {
                return out(web_result::MALFORMED, "", format!("page marker {marker:?} not found"));
            }
            if h.contains(&norm(needle)) {
                out(web_result::HOLDS, needle_n, "")
            } else {
                out(web_result::DOES_NOT_HOLD, "", "")
            }
        }
        WebCheck::Json { guard, select, test } => {
            let doc = match parse_json(&text) {
                Ok(d) => d,
                Err(e) => return out(web_result::MALFORMED, "", format!("page is not strict JSON: {e}")),
            };
            if let Some(g) = guard {
                let want = match parse_json(&g.value) {
                    Ok(v) => v,
                    Err(e) => return out(web_result::MALFORMED, "", format!("guard value is not JSON: {e}")),
                };
                match select_value(&doc, &g.select) {
                    Ok(v) if v.same_as(&want) => {}
                    Ok(v) if v.compare(&want).is_none() => {
                        return out(web_result::MALFORMED, "", "guard: a number's exponent is out of range")
                    }
                    Ok(v) => return out(web_result::MALFORMED, "", format!("not final yet: guard is {}", v.canonical())),
                    Err(e) => return out(web_result::MALFORMED, "", format!("guard: {e}")),
                }
            }
            let found = match select_value(&doc, select) {
                Ok(v) => v,
                Err(e) => return out(web_result::MALFORMED, "", e),
            };
            apply_test(found, test)
        }
    }
}

/// Pick the value a JSON check tests.
pub fn select_value<'a>(doc: &'a Json, select: &JsonSelect) -> Result<&'a Json, String> {
    match select {
        JsonSelect::Pointer { pointer } => doc.pointer(pointer).ok_or_else(|| format!("nothing at {pointer}")),
        JsonSelect::Find { array, key, key_value, field } => {
            let want = parse_json(key_value).map_err(|e| format!("rule key value is not JSON: {e}"))?;
            let Some(Json::Array(items)) = doc.pointer(array) else {
                return Err(format!("no array at {}", if array.is_empty() { "the top level" } else { array }));
            };
            let mut hit = None;
            for it in items {
                let Some(v) = it.pointer(key) else { continue };
                match v.compare(&want) {
                    Some(true) if hit.is_some() => {
                        return Err(format!("more than one item in {array} with {key} = {key_value}"))
                    }
                    Some(true) => hit = Some(it),
                    Some(false) => {}
                    None => return Err(format!("an item in {array} has an unreadable number at {key}")),
                }
            }
            let item = hit.ok_or_else(|| format!("no item in {array} with {key} = {key_value}"))?;
            item.pointer(field).ok_or_else(|| format!("the matching item has nothing at {field}"))
        }
    }
}

fn apply_test(found: &Json, test: &JsonTest) -> Outcome {
    match test {
        JsonTest::Equals { value } => {
            let want = match parse_json(value) {
                Ok(v) => v,
                Err(e) => return out(web_result::MALFORMED, "", format!("rule value is not JSON: {e}")),
            };
            let shown = found.canonical();
            match found.compare(&want) {
                Some(true) => out(web_result::HOLDS, shown, ""),
                Some(false) => out(web_result::DOES_NOT_HOLD, shown, ""),
                None => out(web_result::MALFORMED, shown, "a number's exponent is out of range"),
            }
        }
        JsonTest::Number { cmp, value, decimals, allow_string } => {
            let raw = match found {
                Json::Number(n) => n.clone(),
                Json::String(s) if *allow_string => s.clone(),
                Json::String(_) => {
                    return out(web_result::MALFORMED, found.canonical(), "value is a string (the rule does not allow numeric strings)")
                }
                _ => return out(web_result::MALFORMED, found.canonical(), "value is not a number"),
            };
            match fixed_point(&raw, *decimals) {
                Some(v) => {
                    let holds = cmp_holds(*cmp, v, *value as i128);
                    out(if holds { web_result::HOLDS } else { web_result::DOES_NOT_HOLD }, raw, "")
                }
                None => out(web_result::MALFORMED, raw, format!("not a plain decimal with at most {decimals} decimals")),
            }
        }
        JsonTest::Floor { cmp, value } => {
            // Some sources print numbers as strings ("2450611827.99"); a
            // string must hold a plain decimal.
            let raw = match found {
                Json::Number(n) => n.clone(),
                Json::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'-') => s.clone(),
                _ => return out(web_result::MALFORMED, found.canonical(), "value is not a number"),
            };
            match floor_of(&raw) {
                Some(v) => {
                    let holds = cmp_holds(*cmp, v, *value as i128);
                    out(if holds { web_result::HOLDS } else { web_result::DOES_NOT_HOLD }, raw, "")
                }
                None => out(web_result::MALFORMED, raw, "number out of range"),
            }
        }
    }
}

/// The whole part of a JSON number, rounded down (−2.5 → −3); None if it
/// is unreadable or too large.
fn floor_of(raw: &str) -> Option<i128> {
    let (neg, digits, pos) = decimal_norm(raw)?;
    if pos > 30 {
        return None;
    }
    let whole_digits = if pos <= 0 { String::new() } else if (pos as usize) <= digits.len() {
        digits[..pos as usize].to_string()
    } else {
        format!("{digits}{}", "0".repeat(pos as usize - digits.len()))
    };
    let whole: i128 = if whole_digits.is_empty() { 0 } else { whole_digits.parse().ok()? };
    let has_frac = pos < digits.len() as i64;
    Some(if neg { -whole - i128::from(has_frac) } else { whole })
}

fn cmp_holds(c: Cmp, a: i128, b: i128) -> bool {
    match c {
        Cmp::Gte => a >= b,
        Cmp::Gt => a > b,
        Cmp::Lte => a <= b,
        Cmp::Lt => a < b,
        Cmp::Eq => a == b,
        Cmp::Ne => a != b,
    }
}

fn decode(content_type: Option<&str>, body: &[u8]) -> Result<String, String> {
    // The parameter name is case-insensitive and may have spaces around '='.
    let charset = content_type
        .and_then(|ct| {
            ct.split(';').find_map(|p| {
                let (name, value) = p.split_once('=')?;
                name.trim().eq_ignore_ascii_case("charset").then(|| value.trim())
            })
        })
        .map(|c| c.trim_matches('"').trim().to_ascii_lowercase());
    let text = match charset.as_deref() {
        None | Some("utf-8") | Some("utf8") => {
            let b = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
            std::str::from_utf8(b).map_err(|_| "body is not valid UTF-8".to_string())?.to_string()
        }
        Some(label) => {
            let enc = encoding_rs::Encoding::for_label(label.as_bytes()).ok_or_else(|| format!("unknown charset {label}"))?;
            let (cow, _, had_errors) = enc.decode(body);
            if had_errors {
                return Err(format!("body is not valid {label}"));
            }
            cow.into_owned()
        }
    };
    Ok(text.nfc().collect())
}

/// "12.5" with 2 decimals → 1250. Plain decimals only: no exponent, no sign
/// other than a leading '-', no separators, no more digits than `decimals`.
pub fn fixed_point(s: &str, decimals: u8) -> Option<i128> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.contains('.') && frac.is_empty() {
        return None;
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > decimals as usize {
        return None;
    }
    let mut v: i128 = int.parse().ok()?;
    for _ in 0..decimals {
        v = v.checked_mul(10)?;
    }
    let mut f: i128 = if frac.is_empty() { 0 } else { frac.parse().ok()? };
    for _ in frac.len()..decimals as usize {
        f = f.checked_mul(10)?;
    }
    let v = v.checked_add(f)?;
    Some(if neg { -v } else { v })
}

// ---------------------------------------------------------------- visible text

const SKIP: [&str; 5] = ["script", "style", "noscript", "template", "head"];

/// The page as a reader sees it.
pub fn visible_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // comments
            if lower[i..].starts_with("<!--") {
                i = lower[i..].find("-->").map(|e| i + e + 3).unwrap_or(bytes.len());
                continue;
            }
            let end = match html[i..].find('>') {
                Some(e) => i + e + 1,
                None => break,
            };
            let tag = lower[i + 1..end - 1].trim_start_matches('/');
            let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if !lower[i + 1..].starts_with('/') && SKIP.contains(&name.as_str()) {
                let close = format!("</{name}");
                i = lower[end..].find(&close).map(|e| end + e).unwrap_or(bytes.len());
                i = lower[i..].find('>').map(|e| i + e + 1).unwrap_or(bytes.len());
                continue;
            }
            out.push(' ');
            i = end;
        } else {
            let next = html[i..].find('<').map(|e| i + e).unwrap_or(bytes.len());
            out.push_str(&decode_entities(&html[i..next]));
            i = next;
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").nfc().collect()
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        // Search bytes, not a str slice: byte 12 may fall inside a multi-byte
        // character. ';' is ASCII, so wherever it is found is a char boundary.
        let end = rest.as_bytes()[..rest.len().min(12)].iter().position(|&b| b == b';');
        let decoded = end.and_then(|e| {
            let ent = &rest[1..e];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            ch.map(|c| (c, e + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------- strict JSON

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// Exact decimal text as written.
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// RFC 6901 pointer.
    pub fn pointer(&self, p: &str) -> Option<&Json> {
        if p.is_empty() {
            return Some(self);
        }
        let mut cur = self;
        for raw in p.strip_prefix('/')?.split('/') {
            let token = raw.replace("~1", "/").replace("~0", "~");
            cur = match cur {
                Json::Object(fields) => &fields.iter().find(|(k, _)| *k == token)?.1,
                Json::Array(items) => {
                    if token.len() > 1 && token.starts_with('0') {
                        return None;
                    }
                    items.get(token.parse::<usize>().ok()?)?
                }
                _ => return None,
            };
        }
        Some(cur)
    }

    /// Value equality; numbers compare by exact decimal value (1.50 == 1.5).
    /// A number that can't be read (exponent out of range) is never equal to
    /// anything; use [`Json::compare`] to tell that apart from "different".
    pub fn same_as(&self, other: &Json) -> bool {
        self.compare(other) == Some(true)
    }

    /// Value equality, or `None` when a number met on the way is unreadable
    /// (its exponent is beyond ±1000), which a check reports as MALFORMED.
    pub fn compare(&self, other: &Json) -> Option<bool> {
        match (self, other) {
            (Json::Number(a), Json::Number(b)) => Some(decimal_norm(a)? == decimal_norm(b)?),
            (Json::Array(a), Json::Array(b)) => {
                if a.len() != b.len() {
                    return Some(false);
                }
                let mut eq = true;
                for (x, y) in a.iter().zip(b) {
                    eq &= x.compare(y)?;
                }
                Some(eq)
            }
            (Json::Object(a), Json::Object(b)) => {
                if a.len() != b.len() {
                    return Some(false);
                }
                // Keys are unique (duplicates are refused when parsing).
                let mut eq = true;
                for (k, v) in a {
                    match b.iter().find(|(k2, _)| k2 == k) {
                        Some((_, v2)) => eq &= v.compare(v2)?,
                        None => eq = false,
                    }
                }
                Some(eq)
            }
            _ => Some(self == other),
        }
    }

    pub fn canonical(&self) -> String {
        match self {
            Json::Null => "null".into(),
            Json::Bool(b) => b.to_string(),
            Json::Number(n) => n.clone(),
            Json::String(s) => serde_json::to_string(s).unwrap_or_default(),
            Json::Array(a) => format!("[{}]", a.iter().map(|x| x.canonical()).collect::<Vec<_>>().join(",")),
            Json::Object(o) => {
                let mut f: Vec<&(String, Json)> = o.iter().collect();
                f.sort_by(|a, b| a.0.cmp(&b.0));
                format!(
                    "{{{}}}",
                    f.iter().map(|(k, v)| format!("{}:{}", serde_json::to_string(k).unwrap_or_default(), v.canonical())).collect::<Vec<_>>().join(",")
                )
            }
        }
    }
}

/// A JSON number as (negative, significant digits, decimal point position),
/// or `None` if its exponent is unreadable or beyond ±MAX_EXPONENT.
fn decimal_norm(s: &str) -> Option<(bool, String, i64)> {
    let (neg, s) = s.strip_prefix('-').map(|r| (true, r)).unwrap_or((false, s));
    let (mant, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], s[i + 1..].parse::<i64>().ok()?),
        None => (s, 0),
    };
    if !(-MAX_EXPONENT..=MAX_EXPONENT).contains(&exp) {
        return None;
    }
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let digits = format!("{int}{frac}");
    let point = i64::try_from(int.len()).ok()?.checked_add(exp)?;
    let lead = i64::try_from(digits.len() - digits.trim_start_matches('0').len()).ok()?;
    let d = digits.trim_start_matches('0').trim_end_matches('0').to_string();
    let neg = neg && !d.is_empty();
    let pos = if d.is_empty() { 0 } else { point.checked_sub(lead)? };
    Some((neg, d, pos))
}

#[cfg(test)]
fn decimal_eq(a: &str, b: &str) -> bool {
    matches!((decimal_norm(a), decimal_norm(b)), (Some(x), Some(y)) if x == y)
}

pub fn parse_json(s: &str) -> Result<Json, String> {
    let s = s.strip_prefix('\u{feff}').unwrap_or(s);
    let mut p = Parser { b: s.as_bytes(), i: 0, depth: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() {
        return Err(format!("unexpected text at byte {}", p.i));
    }
    Ok(v)
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: u32,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn expect(&mut self, lit: &str) -> Result<(), String> {
        if self.b[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            Ok(())
        } else {
            Err(format!("expected {lit} at byte {}", self.i))
        }
    }
    fn value(&mut self) -> Result<Json, String> {
        self.depth += 1;
        if self.depth > 64 {
            return Err("nested too deeply".into());
        }
        let v = match self.peek().ok_or("unexpected end")? {
            b'n' => self.expect("null").map(|_| Json::Null),
            b't' => self.expect("true").map(|_| Json::Bool(true)),
            b'f' => self.expect("false").map(|_| Json::Bool(false)),
            b'"' => self.string().map(Json::String),
            b'[' => self.array(),
            b'{' => self.object(),
            b'-' | b'0'..=b'9' => self.number().map(Json::Number),
            c => Err(format!("unexpected '{}' at byte {}", c as char, self.i)),
        };
        self.depth -= 1;
        v
    }
    fn number(&mut self) -> Result<String, String> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            _ => return Err(format!("bad number at byte {start}")),
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("bad number at byte {start}"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("bad number at byte {start}"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        Ok(String::from_utf8_lossy(&self.b[start..self.i]).into_owned())
    }
    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = self.peek().ok_or("unterminated string")?;
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.i += 1;
                    let e = self.peek().ok_or("unterminated escape")?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) {
                                self.expect("\\u")?;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err("bad surrogate pair".into());
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            out.push(char::from_u32(cp).ok_or("bad \\u escape")?);
                        }
                        _ => return Err(format!("bad escape at byte {}", self.i)),
                    }
                }
                0x00..=0x1f => return Err(format!("control character in string at byte {}", self.i)),
                _ => {
                    let len = utf8_len(c);
                    let s = std::str::from_utf8(&self.b[self.i..self.i + len]).map_err(|_| "bad UTF-8")?;
                    out.push_str(s);
                    self.i += len;
                }
            }
        }
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.i..self.i + 4).ok_or("short \\u escape")?;
        self.i += 4;
        u32::from_str_radix(std::str::from_utf8(h).map_err(|_| "bad \\u")?, 16).map_err(|_| "bad \\u escape".into())
    }
    fn array(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut items = vec![];
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Json::Array(items));
        }
        loop {
            self.ws();
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(format!("expected , or ] at byte {}", self.i)),
            }
        }
    }
    fn object(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut fields: Vec<(String, Json)> = vec![];
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Json::Object(fields));
        }
        loop {
            self.ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected a key at byte {}", self.i));
            }
            let k = self.string()?;
            if !seen.insert(k.clone()) {
                return Err(format!("duplicate key {k:?}"));
            }
            self.ws();
            self.expect(":")?;
            self.ws();
            let v = self.value()?;
            fields.push((k, v));
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Json::Object(fields));
                }
                _ => return Err(format!("expected , or }} at byte {}", self.i)),
            }
        }
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_web::JsonGuard;

    fn je(p: &str, v: &str) -> WebCheck {
        WebCheck::Json { guard: None, select: JsonSelect::Pointer { pointer: p.into() }, test: JsonTest::Equals { value: v.into() } }
    }
    fn jn(p: &str, cmp: Cmp, value: i64, decimals: u8, allow_string: bool) -> WebCheck {
        WebCheck::Json {
            guard: None,
            select: JsonSelect::Pointer { pointer: p.into() },
            test: JsonTest::Number { cmp, value, decimals, allow_string },
        }
    }
    fn find(array: &str, key: &str, key_value: &str, field: &str, value: &str) -> WebCheck {
        WebCheck::Json {
            guard: None,
            select: JsonSelect::Find { array: array.into(), key: key.into(), key_value: key_value.into(), field: field.into() },
            test: JsonTest::Equals { value: value.into() },
        }
    }

    #[test]
    fn find_picks_exactly_one_item_whatever_the_order() {
        let body = r#"{"games":[{"id":2,"team":"BOS","score":3},{"id":1,"team":"NYY","score":5}]}"#;
        let swapped = r#"{"games":[{"id":1,"team":"NYY","score":5},{"id":2,"team":"BOS","score":3}]}"#;
        let c = find("/games", "/team", "\"NYY\"", "/score", "5");
        assert_eq!(ev(&c, body), web_result::HOLDS);
        assert_eq!(ev(&c, swapped), web_result::HOLDS, "reordering the list changes nothing");
        assert_eq!(evaluate(&c, 200, None, body.as_bytes()).extracted, "5");
        assert_eq!(ev(&find("/games", "/team", "\"NYY\"", "/score", "4"), body), web_result::DOES_NOT_HOLD);
        // Keys compare as JSON values: 1 matches 1.0, but not "1".
        assert_eq!(ev(&find("/games", "/id", "1.0", "/team", "\"NYY\""), body), web_result::HOLDS);
        assert_eq!(ev(&find("/games", "/id", "\"1\"", "/team", "\"NYY\""), body), web_result::MALFORMED);
        // No match, two matches, or no array: unreadable, never NO.
        assert_eq!(ev(&find("/games", "/team", "\"LAD\"", "/score", "5"), body), web_result::MALFORMED);
        let dup = r#"{"games":[{"team":"NYY","score":5},{"team":"NYY","score":2}]}"#;
        assert_eq!(ev(&c, dup), web_result::MALFORMED);
        assert_eq!(ev(&c, r#"{"games":{"team":"NYY"}}"#), web_result::MALFORMED);
        assert_eq!(ev(&find("/games", "/team", "\"NYY\"", "", r#"{"id":1,"score":5,"team":"NYY"}"#), body), web_result::HOLDS, "empty field: the item itself");
    }
    fn ev(c: &WebCheck, body: &str) -> u8 {
        evaluate(c, 200, Some("application/json"), body.as_bytes()).result
    }

    #[test]
    fn malformed_json_never_holds() {
        let c = je("/status", "\"announced\"");
        assert_eq!(ev(&c, r#"{"status":"announced"}"#), web_result::HOLDS);
        assert_eq!(ev(&c, "\u{feff}{\"status\":\"announced\"}"), web_result::HOLDS, "BOM is stripped");
        for bad in [
            r#"{"status":"announced",}"#,                      // trailing comma
            r#"{"status":"pending","status":"announced"}"#,     // duplicate key
            r#"callback({"status":"announced"})"#,              // JSONP
            r#"{"status":"announced"} // comment"#,             // trailing junk
            r#"{'status':'announced'}"#,                        // single quotes
            r#"{"n": NaN, "status":"announced"}"#,              // NaN
            r#"<html>{"status":"announced"}</html>"#,           // HTML wrapper
        ] {
            assert_eq!(ev(&c, bad), web_result::MALFORMED, "{bad}");
        }
        assert_eq!(ev(&c, r#"{"other":1}"#), web_result::MALFORMED, "missing pointer");
        assert_eq!(ev(&c, r#"{"status":"pending"}"#), web_result::DOES_NOT_HOLD);
    }

    #[test]
    fn numbers_are_exact() {
        let body = r#"{"score": 12.50, "big": 123456789012345678901234567890, "s": "12.50", "c": "1,234"}"#;
        assert_eq!(ev(&jn("/score", Cmp::Eq, 1250, 2, false), body), web_result::HOLDS);
        assert_eq!(ev(&jn("/score", Cmp::Gt, 1250, 2, false), body), web_result::DOES_NOT_HOLD);
        assert_eq!(ev(&jn("/score", Cmp::Gte, 1250, 2, false), body), web_result::HOLDS);
        assert_eq!(ev(&jn("/score", Cmp::Lt, 1300, 2, false), body), web_result::HOLDS);
        assert_eq!(ev(&jn("/score", Cmp::Ne, 1250, 2, false), body), web_result::DOES_NOT_HOLD);
        assert_eq!(ev(&jn("/score", Cmp::Eq, 12, 0, false), body), web_result::MALFORMED, "too many decimals is not rounded");
        assert_eq!(ev(&jn("/s", Cmp::Eq, 1250, 2, false), body), web_result::MALFORMED, "strings need allow_string");
        assert_eq!(ev(&jn("/s", Cmp::Eq, 1250, 2, true), body), web_result::HOLDS);
        assert_eq!(ev(&jn("/c", Cmp::Gt, 0, 0, true), body), web_result::MALFORMED, "thousands separators are refused");
        assert_eq!(ev(&je("/score", "12.5"), body), web_result::HOLDS, "1.50 == 1.5");
        assert_eq!(ev(&je("/score", "1.25e1"), body), web_result::HOLDS);
        assert_eq!(ev(&je("/big", "123456789012345678901234567890"), body), web_result::HOLDS, "no float rounding");
        assert_eq!(ev(&je("/big", "123456789012345678901234567891"), body), web_result::DOES_NOT_HOLD);
    }

    #[test]
    fn visible_text_is_what_a_reader_sees() {
        let html = "<html><head><title>x Winners</title><script>var s='Winners announced';</script></head>\
                    <body><h1>The <b>Win</b>ners &amp; finalists</h1><!-- Winners announced --><p>are&nbsp;announced</p></body></html>";
        let vis = |t: &str, ci: bool| WebCheck::TextContains { text: t.into(), marker: "finalists".into(), visible: true, case_insensitive: ci };
        let raw = |t: &str| WebCheck::TextContains { text: t.into(), marker: "finalists".into(), visible: false, case_insensitive: false };
        let ev = |c: &WebCheck| evaluate(c, 200, Some("text/html; charset=utf-8"), html.as_bytes()).result;
        assert_eq!(ev(&vis("The Win ners & finalists", false)), web_result::HOLDS, "tags become word breaks");
        assert_eq!(ev(&vis("are announced", false)), web_result::HOLDS, "&nbsp; and whitespace collapse");
        assert_eq!(ev(&vis("Winners announced", false)), web_result::DOES_NOT_HOLD, "script and comment text is not visible");
        assert_eq!(ev(&raw("Winners announced")), web_result::HOLDS, "but it is in the raw body");
        assert_eq!(ev(&vis("FINALISTS", true)), web_result::HOLDS);
        assert_eq!(ev(&vis("FINALISTS", false)), web_result::DOES_NOT_HOLD);
        // NFC: "é" as one code point matches "e" + combining accent in the page.
        let nfd = "<p>Caf\u{0065}\u{0301} open</p>";
        let c = WebCheck::TextContains { text: "Caf\u{00e9} open".into(), marker: "open".into(), visible: true, case_insensitive: false };
        assert_eq!(evaluate(&c, 200, None, nfd.as_bytes()).result, web_result::HOLDS);
        assert_eq!(evaluate(&c, 503, None, nfd.as_bytes()).result, web_result::FETCH_FAILED);
        assert_eq!(evaluate(&c, 200, None, &[0xff, 0xfe, 0x00]).result, web_result::MALFORMED);
        // A bot-check page without the marker is unreadable, not "the text isn't there".
        let block = "<html><body><h1>Checking your browser</h1></body></html>";
        assert_eq!(ev(&vis("Winners announced", false)), web_result::DOES_NOT_HOLD);
        assert_eq!(evaluate(&vis("Winners announced", false), 200, Some("text/html"), block.as_bytes()).result, web_result::MALFORMED);
    }

    #[test]
    fn entities_next_to_multibyte_text_do_not_panic() {
        // Byte 12 after '&' falls inside 'é' (2 bytes each): must not slice there.
        assert_eq!(decode_entities("&amp;éééé"), "&éééé");
        assert_eq!(decode_entities("&ééééééé;"), "&ééééééé;");
        assert_eq!(decode_entities("a &😀😀😀 b"), "a &😀😀😀 b");
        assert_eq!(decode_entities("x &#233; &#xE9; &lt;"), "x é é <");
        let html = "<p>Caf&eacute;éééééé open &amp;éééé</p>";
        let c = WebCheck::TextContains { text: "open".into(), marker: "open".into(), visible: true, case_insensitive: false };
        assert_eq!(evaluate(&c, 200, Some("text/html"), html.as_bytes()).result, web_result::HOLDS);
    }

    #[test]
    fn huge_exponents_are_unreadable_never_equal() {
        assert!(decimal_eq("1e3", "1000"));
        assert!(decimal_eq("1E+3", "1000.0"));
        assert!(decimal_eq("-2.5e-1", "-0.25"));
        assert!(decimal_eq("1e1000", "10e999"));
        // Out of i64 range: used to parse as exponent 0 and equal 1.
        assert!(!decimal_eq("1e9223372036854775808", "1"));
        assert!(!decimal_eq("1e9223372036854775807", "1e9223372036854775807"), "overflow would panic; now unreadable");
        assert!(!decimal_eq("1e-9223372036854775808", "1e-9223372036854775808"));
        assert!(!decimal_eq("1e1001", "1e1001"));
        let body = r#"{"n": 1e9223372036854775808, "ok": 1, "list": [{"id": 1e99999, "v": 1}, {"id": 2, "v": 2}]}"#;
        assert_eq!(ev(&je("/n", "1"), body), web_result::MALFORMED);
        assert_eq!(ev(&je("/n", "2"), body), web_result::MALFORMED);
        assert_eq!(ev(&je("/ok", "1e9223372036854775808"), body), web_result::MALFORMED, "the rule's own value too");
        assert_eq!(ev(&je("/ok", "1e0"), body), web_result::HOLDS);
        assert_eq!(ev(&find("/list", "/id", "2", "/v", "2"), body), web_result::MALFORMED, "an unreadable key may hide a second match");
        assert_eq!(ev(&jn("/n", Cmp::Gt, 0, 0, false), body), web_result::MALFORMED);
    }

    #[test]
    fn many_keys_parse_and_duplicates_are_refused() {
        let mut body = String::from("{");
        for i in 0..50_000 {
            body += &format!("\"k{i}\":{i},");
        }
        body += "\"last\":true}";
        assert_eq!(ev(&je("/k49999", "49999"), &body), web_result::HOLDS);
        let dup = body.replacen("\"last\"", "\"k7\"", 1);
        assert_eq!(ev(&je("/k1", "1"), &dup), web_result::MALFORMED);
    }

    #[test]
    fn charset_parameter_is_case_insensitive() {
        let latin1 = b"caf\xe9 open";
        let c = WebCheck::TextContains { text: "café".into(), marker: "open".into(), visible: false, case_insensitive: false };
        for ct in ["text/plain; charset=iso-8859-1", "text/plain; Charset=ISO-8859-1", "text/plain;CHARSET = \"iso-8859-1\"", "text/plain ; charset= iso-8859-1 "] {
            assert_eq!(evaluate(&c, 200, Some(ct), latin1).result, web_result::HOLDS, "{ct}");
        }
        // Without the charset it is (invalid) UTF-8.
        assert_eq!(evaluate(&c, 200, Some("text/plain"), latin1).result, web_result::MALFORMED);
        assert_eq!(decode(Some("text/plain; CharSet=UTF-8"), "é".as_bytes()).unwrap(), "é");
    }

    #[test]
    fn extracted_is_clipped_to_64_bytes_on_a_char_boundary() {
        assert_eq!(MAX_EXTRACTED_BYTES, 64);
        assert_eq!(clip(&"a".repeat(100)).len(), 64);
        let s = format!("{}é", "a".repeat(63)); // 'é' straddles byte 64
        assert_eq!(clip(&s), "a".repeat(63));
        let long = "x".repeat(90);
        let c = WebCheck::TextContains { text: long.clone(), marker: "x".into(), visible: false, case_insensitive: false };
        assert_eq!(evaluate(&c, 200, None, long.as_bytes()).extracted.len(), 64);
    }

    #[test]
    fn a_guard_keeps_unfinished_pages_out() {
        let c = WebCheck::Json {
            guard: Some(JsonGuard { select: JsonSelect::Pointer { pointer: "/status".into() }, value: "\"Final\"".into() }),
            select: JsonSelect::Pointer { pointer: "/home".into() },
            test: JsonTest::Number { cmp: Cmp::Gte, value: 7, decimals: 0, allow_string: false },
        };
        assert_eq!(ev(&c, r#"{"status":"Final","home":8}"#), web_result::HOLDS);
        assert_eq!(ev(&c, r#"{"status":"Final","home":6}"#), web_result::DOES_NOT_HOLD);
        assert_eq!(ev(&c, r#"{"status":"Live","home":6}"#), web_result::MALFORMED, "mid-game is not evidence of NO");
        assert_eq!(ev(&c, r#"{"home":6}"#), web_result::MALFORMED);
    }

    #[test]
    fn floor_reads_any_decimals() {
        assert_eq!(floor_of("294010286.63858014"), Some(294_010_286));
        assert_eq!(floor_of("59555"), Some(59_555));
        assert_eq!(floor_of("0.241145"), Some(0));
        assert_eq!(floor_of("-2.5"), Some(-3));
        assert_eq!(floor_of("-2"), Some(-2));
        assert_eq!(floor_of("1.5e3"), Some(1_500));
        assert_eq!(floor_of("1e40"), None);
        assert_eq!(floor_of("2450611827.99772"), Some(2_450_611_827));
    }
}
