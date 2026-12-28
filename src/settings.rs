//! Reversible shorthand for flat Orca setting maps. Any deviation from the
//! expected JSON layout (including duplicate keys or escapes) stays literal.
use crate::Result;
use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::{Map, Value, ser::PrettyFormatter};
use std::{
    collections::HashSet,
    fmt::Write,
    io::{self, Write as _},
};

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_ITEMS: usize = 65_536;
const MAX_REPEAT: usize = 4096;

fn key_ok(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

// Before building a DOM, charge one item for the start of each container
// (even an empty one) and for each subsequent element. In valid JSON every
// colon outside strings corresponds to exactly one object key.
fn scan(src: &str, items: &mut usize) -> Result<usize> {
    let mut keys = 0;
    let mut quoted = false;
    let mut bytes = src.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'\\' if quoted => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            b'{' | b'[' | b',' if !quoted => {
                *items = items.checked_sub(1).ok_or("too many setting items")?;
            }
            b':' if !quoted => keys += 1,
            _ => {}
        }
    }
    Ok(keys)
}

fn key_count(v: &Value) -> usize {
    match v {
        Value::Object(m) => m.len() + m.values().map(key_count).sum::<usize>(),
        Value::Array(a) => a.iter().map(key_count).sum(),
        _ => 0,
    }
}

pub fn parse(src: &str) -> Result<Map<String, Value>> {
    if src.len() > MAX_BYTES {
        return Err("settings too large".into());
    }
    let mut items = MAX_ITEMS;
    let keys = scan(src, &mut items)?;
    let obj: Map<String, Value> = serde_json::from_str(src)?;
    // A duplicate, including an escaped spelling, loses at least one key.
    if keys != obj.len() + obj.values().map(key_count).sum::<usize>() {
        return Err("duplicate setting key".into());
    }
    Ok(obj)
}

pub fn compact(src: &str) -> Option<String> {
    if !src.starts_with("{\n") || !src.ends_with("}\n") {
        return None;
    }
    let obj = parse(src).ok()?;
    let mut result = String::new();
    for (k, v) in obj {
        if !key_ok(&k) {
            return None;
        }
        if let Some(a) = v.as_array() {
            if !a.iter().all(Value::is_string) {
                return None;
            }
            if (2..=MAX_REPEAT).contains(&a.len()) && a.iter().all(|x| x == &a[0]) {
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
    restore_bounded(s, MAX_BYTES)
}

// Stream the same JSON layout used by Orca. Only one line's decoded
// values are live at a time, including for repeated strings.
struct Output {
    bytes: Vec<u8>,
    remaining: usize,
}

impl io::Write for Output {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(buf.len())
            .ok_or_else(|| io::Error::other("settings too large"))?;
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Repeated(String, usize);

impl Serialize for Repeated {
    fn serialize<S: Serializer>(&self, ser: S) -> std::result::Result<S::Ok, S::Error> {
        ser.collect_seq(std::iter::repeat_n(&self.0, self.1))
    }
}

pub fn restore_bounded(s: &str, limit: usize) -> Result<String> {
    if s.len() > MAX_BYTES {
        return Err("settings too large".into());
    }
    let mut keys = HashSet::new();
    let mut items = MAX_ITEMS;
    let mut out = Output {
        bytes: Vec::new(),
        remaining: limit.min(MAX_BYTES),
    };
    let mut ser =
        serde_json::Serializer::with_formatter(&mut out, PrettyFormatter::with_indent(b"    "));
    let mut map = ser.serialize_map(None)?;
    for line in s.lines() {
        let (key, value) = line.split_once('=').ok_or("invalid setting")?;
        items = items.checked_sub(1).ok_or("too many setting items")?;
        if !key_ok(key) || !keys.insert(key) {
            return Err("invalid or duplicate setting key".into());
        }
        if value.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            let (count, raw) = value.split_once('*').ok_or("bad array repetition")?;
            let n = count.parse::<usize>()?;
            if !(2..=MAX_REPEAT).contains(&n) {
                return Err("invalid repetition count".into());
            }
            items = items.checked_sub(n).ok_or("too many setting items")?;
            let text: String = serde_json::from_str(raw)?;
            if text.len() > limit.min(MAX_BYTES) / n {
                return Err("settings too large".into());
            }
            map.serialize_entry(key, &Repeated(text, n))?;
        } else if value.trim_start().starts_with('[') {
            scan(value, &mut items)?;
            map.serialize_entry(key, &serde_json::from_str::<Vec<String>>(value)?)?;
        } else {
            map.serialize_entry(key, &serde_json::from_str::<String>(value)?)?;
        }
    }
    map.end()?;
    out.write_all(b"\n")?;
    Ok(String::from_utf8(out.bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_duplicates_without_counting_string_contents() {
        let s = r#"{"a": [{"b": "\"\\:,{"}], "c:": 3}"#;
        assert!(parse(s).is_ok());
        assert!(parse(r#"{"a":[{"b":1,"\u0062":2}]}"#).is_err());
        assert!(parse(r#"{"b":1,"b":2}"#).is_err());
        assert!(restore("a=\"1\"\na=\"2\"\n").is_err());
    }

    #[test]
    fn exact_output_limit_includes_pretty_format_and_newline() {
        let packed = "a=2*\"á\\\"\"\nb=[\"1\",\"2\"]\nc=[]\nd=\"\\n\"\n";
        let expected = "{\n    \"a\": [\n        \"á\\\"\",\n        \"á\\\"\"\n    ],\n    \"b\": [\n        \"1\",\n        \"2\"\n    ],\n    \"c\": [],\n    \"d\": \"\\n\"\n}\n";
        assert_eq!(restore_bounded(packed, expected.len()).unwrap(), expected);
        assert!(restore_bounded(packed, expected.len() - 1).is_err());
        assert_eq!(compact(expected).as_deref(), Some(packed));
    }

    #[test]
    fn rejects_excess_items_both_explicit_and_repeated() {
        let array = format!("[{}\"\"]", "\"\",".repeat(MAX_ITEMS - 1));
        assert!(restore(&format!("a={array}\n")).is_err());
        assert!(parse(&format!("{{\"a\":{array}}}")).is_err());
        let repeats: String = (0..16).map(|i| format!("a{i}=4096*\"\"\n")).collect();
        assert!(restore(&repeats).is_err());
        assert!(restore("a=4096*\"\"\n").is_ok());
        assert!(restore("a=4097*\"\"\n").is_err());
        assert!(restore(&format!("a=4096*\"{}\"\n", "x".repeat(2049))).is_err());
    }

    #[test]
    fn oversized_valid_json_stays_literal() {
        let src = format!("{{\n    \"x\": \"{}\"\n}}\n", "x".repeat(MAX_BYTES));
        assert!(compact(&src).is_none());
        assert!(parse(&src).is_err());
    }
}
