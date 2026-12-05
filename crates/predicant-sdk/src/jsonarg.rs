//! Reading numbers and flags from JSON that people and agents write.
//!
//! A whole number may come as a JSON number (`100`, `100.0`) or as its text
//! (`"100"`); a flag as `true`/`false` or `"true"`/`"false"`. Anything else
//! that is present (a fraction, a negative where none is allowed, a word, an
//! object) is an error naming the field, never a silent default. Missing and
//! `null` mean "not given".

use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn whole(v: &Value) -> Option<i128> {
    match v {
        Value::Number(n) => n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from)).or_else(|| {
            let f = n.as_f64()?;
            (f.fract() == 0.0 && f.abs() < 9.2e18).then_some(f as i128)
        }),
        Value::String(s) => {
            let t = s.trim();
            let digits = t.strip_prefix('-').unwrap_or(t);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            t.parse::<i128>().ok()
        }
        _ => None,
    }
}

fn shown(v: &Value) -> String {
    let s = v.to_string();
    if s.len() > 40 {
        format!("{}…", &s[..s.char_indices().nth(40).map(|(i, _)| i).unwrap_or(s.len())])
    } else {
        s
    }
}

/// A whole number in `T`'s range from a JSON value (number or numeric text).
pub fn whole_as<T: TryFrom<i128>>(v: &Value, name: &str) -> Result<T, String> {
    let n = whole(v).ok_or_else(|| format!("{name} must be a whole number (as a number or numeric text), not {}", shown(v)))?;
    T::try_from(n).map_err(|_| format!("{name} is out of range: {n}"))
}

/// `obj[key]` as a whole number in `T`'s range; `None` when missing or null.
pub fn opt<T: TryFrom<i128>>(obj: &Value, key: &str) -> Result<Option<T>, String> {
    opt_named(obj, key, key)
}

/// As [`opt`], with `name` (e.g. `params.b`) in the error.
pub fn opt_named<T: TryFrom<i128>>(obj: &Value, key: &str, name: &str) -> Result<Option<T>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => whole_as(v, name).map(Some),
    }
}

/// `obj[key]` as a flag (`true`, `false`, `"true"`, `"false"`); `None` when missing or null.
pub fn opt_bool(obj: &Value, key: &str, name: &str) -> Result<Option<bool>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::String(s)) if s.trim() == "true" => Ok(Some(true)),
        Some(Value::String(s)) if s.trim() == "false" => Ok(Some(false)),
        Some(v) => Err(format!("{name} must be true or false, not {}", shown(v))),
    }
}

/// Serde `deserialize_with` helpers for typed request bodies, with the same
/// rules: `#[serde(deserialize_with = "jsonarg::de::whole")]` for a required
/// field, `#[serde(default, deserialize_with = "jsonarg::de::opt_whole")]`
/// for an optional one.
pub mod de {
    use super::*;

    pub fn whole<'de, D: Deserializer<'de>, T: TryFrom<i128>>(d: D) -> Result<T, D::Error> {
        let v = Value::deserialize(d)?;
        super::whole_as(&v, "value").map_err(serde::de::Error::custom)
    }

    pub fn opt_whole<'de, D: Deserializer<'de>, T: TryFrom<i128>>(d: D) -> Result<Option<T>, D::Error> {
        let v = Value::deserialize(d)?;
        if v.is_null() {
            return Ok(None);
        }
        super::whole_as(&v, "value").map(Some).map_err(serde::de::Error::custom)
    }

    pub fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        let v = Value::deserialize(d)?;
        super::opt_bool(&serde_json::json!({ "v": v }), "v", "value")
            .map_err(serde::de::Error::custom)?
            .ok_or_else(|| serde::de::Error::custom("value must be true or false"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_and_numeric_text() {
        let o = json!({"a": 100, "b": "100", "c": " 7 ", "d": 100.0, "e": "-5", "n": null});
        assert_eq!(opt::<u64>(&o, "a").unwrap(), Some(100));
        assert_eq!(opt::<u64>(&o, "b").unwrap(), Some(100));
        assert_eq!(opt::<u16>(&o, "c").unwrap(), Some(7));
        assert_eq!(opt::<u64>(&o, "d").unwrap(), Some(100));
        assert_eq!(opt::<i64>(&o, "e").unwrap(), Some(-5));
        assert_eq!(opt::<u64>(&o, "missing").unwrap(), None);
        assert_eq!(opt::<u64>(&o, "n").unwrap(), None);
    }

    #[test]
    fn refuses_what_isnt_a_whole_number() {
        let o = json!({"f": 1.5, "w": "lots", "neg": -1, "neg_s": "-1", "big": 70000, "x": "1e6", "h": "0x10", "b": true, "e": ""});
        for k in ["f", "w", "x", "h", "b", "e"] {
            let err = opt::<u64>(&o, k).unwrap_err();
            assert!(err.contains(k) && err.contains("whole number"), "{k}: {err}");
        }
        assert!(opt::<u64>(&o, "neg").unwrap_err().contains("out of range"));
        assert!(opt::<u64>(&o, "neg_s").unwrap_err().contains("out of range"));
        assert!(opt::<u16>(&o, "big").unwrap_err().contains("out of range"));
        assert!(opt_named::<u64>(&o, "w", "params.b").unwrap_err().starts_with("params.b "));
    }

    #[test]
    fn flags() {
        let o = json!({"t": true, "ts": "true", "fs": "false", "one": 1, "word": "yes"});
        assert_eq!(opt_bool(&o, "t", "t").unwrap(), Some(true));
        assert_eq!(opt_bool(&o, "ts", "ts").unwrap(), Some(true));
        assert_eq!(opt_bool(&o, "fs", "fs").unwrap(), Some(false));
        assert_eq!(opt_bool(&o, "missing", "m").unwrap(), None);
        assert!(opt_bool(&o, "one", "one").is_err());
        assert!(opt_bool(&o, "word", "word").is_err());
    }

    #[test]
    fn serde_helpers() {
        #[derive(Deserialize)]
        struct B {
            #[serde(deserialize_with = "de::whole")]
            n: u64,
            #[serde(default, deserialize_with = "de::opt_whole")]
            o: Option<u16>,
            #[serde(deserialize_with = "de::flag")]
            f: bool,
        }
        let b: B = serde_json::from_value(json!({"n": "12", "o": 3, "f": "true"})).unwrap();
        assert_eq!((b.n, b.o, b.f), (12, Some(3), true));
        let b: B = serde_json::from_value(json!({"n": 1, "f": false})).unwrap();
        assert_eq!(b.o, None);
        let b: B = serde_json::from_value(json!({"n": 1, "o": null, "f": false})).unwrap();
        assert_eq!(b.o, None);
        let e = serde_json::from_value::<B>(json!({"n": "twelve", "f": true})).err().unwrap().to_string();
        assert!(e.contains("whole number"), "{e}");
    }
}
