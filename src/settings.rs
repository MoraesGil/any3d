//! Reversible shorthand for flat Orca setting maps. Any deviation from the
//! expected JSON layout (including duplicate keys or escapes) stays literal.
use crate::{LIMIT, Result};
use serde::Serialize;
use serde_json::{Map, Serializer, Value, ser::PrettyFormatter};
use std::fmt::Write;

fn key_ok(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn compact(src: &str) -> Option<String> {
    if !src.starts_with("{\n") || !src.ends_with("}\n") {
        return None;
    }
    let obj: Map<String, Value> = serde_json::from_str(src).ok()?;
    let mut result = String::new();
    for (k, v) in obj {
        if !key_ok(&k) {
            return None;
        }
        if let Some(a) = v.as_array() {
            if !a.iter().all(Value::is_string) {
                return None;
            }
            if a.len() > 1 && a.len() <= 4096 && a.iter().all(|x| x == &a[0]) {
                writeln!(result, "{k}={}*{}", a.len(), a[0]).ok()?;
                continue;
            }
        } else if !v.is_string() {
            return None;
        }
        writeln!(result, "{k}={v}").ok()?;
    }
    if result.is_empty() || result.len() >= src.len() {
        return None;
    }
    (restore(&result).ok()? == src).then_some(result)
}

pub fn restore(s: &str) -> Result<String> {
    let mut obj = Map::new();
    let mut budget = LIMIT;
    for line in s.lines() {
        let (key, value) = line.split_once('=').ok_or("invalid setting")?;
        if !key_ok(key) || obj.contains_key(key) {
            return Err("invalid or duplicate setting key".into());
        }
        let v = if value.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            let (count, raw) = value.split_once('*').ok_or("bad array repetition")?;
            let n = count.parse::<usize>()?;
            if !(2..=4096).contains(&n) {
                return Err("invalid repetition count".into());
            }
            budget = budget
                .checked_sub(n.saturating_mul(raw.len() + 32))
                .ok_or("setting too large")?;
            let text: String = serde_json::from_str(raw)?;
            Value::Array(vec![Value::String(text); n])
        } else {
            let v: Value = serde_json::from_str(value)?;
            if !v.is_string() && !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)) {
                return Err("invalid setting type".into());
            }
            v
        };
        obj.insert(key.to_owned(), v);
    }
    let mut out = Vec::new();
    obj.serialize(&mut Serializer::with_formatter(
        &mut out,
        PrettyFormatter::with_indent(b"    "),
    ))?;
    out.push(b'\n');
    if out.len() > LIMIT {
        return Err("settings too large".into());
    }
    Ok(String::from_utf8(out)?)
}
