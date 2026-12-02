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
    // At most 96 bytes, on a character boundary.
    let mut end = s.len().min(96);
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
            let mut hits = items.iter().filter(|it| it.pointer(key).is_some_and(|v| v.same_as(&want)));
            let item = hits.next().ok_or_else(|| format!("no item in {array} with {key} = {key_value}"))?;
            if hits.next().is_some() {
                return Err(format!("more than one item in {array} with {key} = {key_value}"));
            }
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
            if found.same_as(&want) {
                out(web_result::HOLDS, shown, "")
            } else {
                out(web_result::DOES_NOT_HOLD, shown, "")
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
    }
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
    let charset = content_type
        .and_then(|ct| ct.split(';').map(str::trim).find_map(|p| p.strip_prefix("charset=")))
        .map(|c| c.trim_matches('"').to_ascii_lowercase());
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
        let end = rest[..rest.len().min(12)].find(';');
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
    pub fn same_as(&self, other: &Json) -> bool {
        match (self, other) {
            (Json::Number(a), Json::Number(b)) => decimal_eq(a, b),
            (Json::Array(a), Json::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same_as(y)),
            (Json::Object(a), Json::Object(b)) => {
                a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(k2, v2)| k == k2 && v.same_as(v2)))
            }
            _ => self == other,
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

fn decimal_eq(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> (bool, String, String, i64) {
        let (neg, s) = s.strip_prefix('-').map(|r| (true, r)).unwrap_or((false, s));
        let (mant, exp) = match s.find(['e', 'E']) {
            Some(i) => (&s[..i], s[i + 1..].parse::<i64>().unwrap_or(0)),
            None => (s, 0),
        };
        let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
        let digits = format!("{int}{frac}");
        let point = int.len() as i64 + exp;
        let lead = digits.len() - digits.trim_start_matches('0').len();
        let d = digits.trim_start_matches('0').trim_end_matches('0').to_string();
        let neg = neg && !d.is_empty();
        (neg, d.clone(), String::new(), if d.is_empty() { 0 } else { point - lead as i64 })
    }
    norm(a) == norm(b)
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
            if fields.iter().any(|(e, _)| *e == k) {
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
}
