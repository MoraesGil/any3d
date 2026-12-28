use crate::{LIMIT, Member, Part, Result, mesh::Group, settings};
use std::{
    collections::{HashMap, HashSet},
    fmt::{self, Write},
};

const HEADER: &str = "3MF-PROPS/1\n@F file | @J JSON file, key=value, n*string repeats in array | @L line | @= line IDs | @+ fragment | @@ literal @\n@D attributes | @V vertices | @T triangles | count then symbol+length runs from index 0 (- absent)\n";

const MAX_MEMBERS: usize = 16_384;
// Count table entries separately from payload bytes. Dense tables of short
// strings otherwise cost much more heap space than their serialized length.
const MAX_SYMBOLS: usize = 262_144;
const TRAILER: &str = "@END\n";

// Bound every write, including dictionaries, member headers and the trailer.
struct Pack {
    text: String,
    remaining: usize,
}

impl Write for Pack {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.remaining = self.remaining.checked_sub(text.len()).ok_or(fmt::Error)?;
        self.text.push_str(text);
        Ok(())
    }
}

fn charge(budget: &mut usize, cost: usize) -> Result<()> {
    *budget = budget.checked_sub(cost).ok_or("decoded data too large")?;
    Ok(())
}

fn symbol(mut n: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'a' + (n % 26) as u8) as char);
        if n < 26 {
            return s;
        }
        n = n / 26 - 1;
    }
}

fn ranked(counts: HashMap<&str, usize>) -> Vec<(&str, usize)> {
    let mut v: Vec<_> = counts.into_iter().collect();
    v.sort_unstable_by_key(|&(s, n)| (std::cmp::Reverse(n), s));
    v
}

pub fn encode(members: Vec<Member>) -> Result<String> {
    encode_bounded(members, LIMIT)
}

fn encode_bounded(mut members: Vec<Member>, limit: usize) -> Result<String> {
    if members.is_empty() || members.len() > MAX_MEMBERS {
        return Err("invalid member count".into());
    }
    // Account for original text before compacting it. Use the same costs
    // as decode so every successfully written pack fits its read budget.
    let mut budget = limit;
    let mut json = HashSet::new();
    for member in &mut members {
        for part in &member.parts {
            match part {
                Part::Text(text) => charge(&mut budget, text.len())?,
                Part::Group(g) => {
                    charge(&mut budget, size_of::<Part>())?;
                    for (_, attrs) in &g.runs {
                        charge(&mut budget, attrs.len() + size_of::<(u32, String)>())?;
                    }
                }
            }
        }
        if let [Part::Text(s)] = member.parts.as_mut_slice()
            && let Some(packed) = settings::compact(s)
        {
            json.insert(member.name.clone());
            *s = packed;
        }
    }
    let mut lines = HashMap::new();
    let mut attrs = HashMap::new();
    for p in members.iter().flat_map(|m| &m.parts) {
        match p {
            Part::Text(s) => {
                for line in s.split_inclusive('\n') {
                    if line.ends_with('\n') && line.len() >= 12 && lines.len() < MAX_SYMBOLS {
                        *lines.entry(line).or_default() += 1;
                    }
                }
            }
            Part::Group(g) => {
                for (_, a) in &g.runs {
                    if !a.is_empty() {
                        *attrs.entry(a.as_str()).or_default() += 1;
                        if attrs.len() > MAX_SYMBOLS {
                            return Err("too many distinct mesh attributes".into());
                        }
                    }
                }
            }
        }
    }
    let mut out = Pack {
        text: String::new(),
        remaining: limit,
    };
    out.write_str(HEADER)?;
    let mut dict = HashMap::new();
    for (i, (s, _)) in ranked(attrs).into_iter().enumerate() {
        let key = symbol(i);
        writeln!(out, "@D {key} {s}")?;
        dict.insert(s, key);
    }
    let mut ids = HashMap::new();
    for (line, n) in ranked(lines) {
        if n > 1 && (n - 1) * line.len() > 10 + 4 * n {
            let id = ids.len();
            write!(out, "@L {id} {line}")?;
            ids.insert(line, id);
        }
    }
    for m in &members {
        let kind = if json.contains(&m.name) { 'J' } else { 'F' };
        writeln!(out, "@{kind} {}", m.name)?;
        for p in &m.parts {
            match p {
                Part::Text(s) => {
                    let mut pending = false;
                    for line in s.split_inclusive('\n') {
                        if let Some(id) = ids.get(line) {
                            if !pending {
                                out.write_str("@=")?;
                                pending = true;
                            }
                            write!(out, " {id}")?;
                        } else {
                            if pending {
                                out.write_char('\n')?;
                                pending = false;
                            }
                            if !line.ends_with('\n') {
                                writeln!(out, "@+{line}")?;
                            } else {
                                if line.starts_with('@') {
                                    out.write_char('@')?;
                                }
                                out.write_str(line)?;
                            }
                        }
                    }
                    if pending {
                        out.write_char('\n')?;
                    }
                }
                Part::Group(g) => {
                    write!(out, "@{} {} ", if g.faces { 'T' } else { 'V' }, g.count)?;
                    for (len, a) in &g.runs {
                        let tag = if a.is_empty() {
                            "-"
                        } else {
                            dict[a.as_str()].as_str()
                        };
                        write!(out, "{tag}{len}")?;
                    }
                    out.write_char('\n')?;
                }
            }
        }
    }
    out.write_str(TRAILER)?;
    Ok(out.text)
}

fn parse_group(line: &str, dict: &HashMap<&str, &str>, budget: &mut usize) -> Result<Group> {
    let (count, mut runs) = line[3..].split_once(' ').ok_or("missing runs")?;
    charge(budget, size_of::<Part>())?;
    let mut g = Group::new(line.starts_with("@T"));
    while !runs.is_empty() {
        let split = runs
            .find(|c: char| c.is_ascii_digit())
            .ok_or("missing run length")?;
        let (code, rest) = runs.split_at(split);
        let a = if code == "-" {
            ""
        } else {
            *dict.get(code).ok_or("unknown attribute code")?
        };
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let n = rest[..end].parse()?;
        charge(budget, a.len() + size_of::<(u32, String)>())?;
        g.add(n, a)?;
        runs = &rest[end..];
    }
    if g.count != count.parse::<u32>()? {
        return Err("wrong run total".into());
    }
    Ok(g)
}

fn flush(m: &mut Member, buf: &mut String) {
    if !buf.is_empty() {
        m.parts.push(Part::Text(std::mem::take(buf)));
    }
}

pub fn decode(src: &str) -> Result<Vec<Member>> {
    decode_bounded(src, LIMIT)
}

fn decode_bounded(src: &str, limit: usize) -> Result<Vec<Member>> {
    if src.len() > limit {
        return Err("pack too large".into());
    }
    let body = src
        .strip_prefix(HEADER)
        .and_then(|s| s.strip_suffix(TRAILER))
        .ok_or("invalid props header or trailer")?;
    let mut dict = HashMap::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut names = HashSet::new();
    let mut json = false;
    let mut result: Vec<Member> = Vec::new();
    let mut text = String::new();
    let mut budget = limit;
    for record in body.split_inclusive('\n') {
        let line = record.strip_suffix('\n').ok_or("truncated record")?;
        if let Some(name) = line
            .strip_prefix("@F ")
            .or_else(|| line.strip_prefix("@J "))
        {
            if result.len() >= MAX_MEMBERS {
                return Err("too many members".into());
            }
            if name.is_empty() || name.chars().any(char::is_control) || !names.insert(name) {
                return Err("empty or duplicate member".into());
            }
            if let Some(m) = result.last_mut() {
                finish(m, &mut text, json, &mut budget)?;
            }
            json = line.starts_with("@J ");
            result.push(Member {
                name: name.to_owned(),
                parts: Vec::new(),
            });
        } else if let Some(entry) = line.strip_prefix("@D ") {
            if dict.len() >= MAX_SYMBOLS {
                return Err("too many distinct mesh attributes".into());
            }
            let (id, value) = entry.split_once(' ').ok_or("bad attribute")?;
            if id != symbol(dict.len()) || value.is_empty() || !result.is_empty() {
                return Err("invalid attribute ID".into());
            }
            dict.insert(id, value);
        } else if let Some(entry) = record.strip_prefix("@L ") {
            if lines.len() >= MAX_SYMBOLS {
                return Err("too many repeated lines".into());
            }
            let (id, value) = entry.split_once(' ').ok_or("bad line")?;
            if id.parse::<usize>()? != lines.len() || !result.is_empty() {
                return Err("invalid line ID".into());
            }
            lines.push(value);
        } else {
            let m = result.last_mut().ok_or("missing member")?;
            if line.starts_with("@T ") || line.starts_with("@V ") {
                if json {
                    return Err("invalid JSON section".into());
                }
                flush(m, &mut text);
                m.parts
                    .push(Part::Group(parse_group(line, &dict, &mut budget)?));
            } else {
                let mut append = |chunk: &str| -> Result<()> {
                    charge(&mut budget, chunk.len())?;
                    if json && chunk.len() > settings::MAX_BYTES - text.len() {
                        return Err("settings too large".into());
                    }
                    text.push_str(chunk);
                    Ok(())
                };
                if let Some(seq) = line.strip_prefix("@= ") {
                    for id in seq.split(' ') {
                        append(lines.get(id.parse::<usize>()?).ok_or("unknown line ID")?)?;
                    }
                } else if let Some(frag) = line.strip_prefix("@+") {
                    append(frag)?;
                } else if record.starts_with("@@") {
                    append(&record[1..])?;
                } else if line.starts_with('@') {
                    return Err("unknown command".into());
                } else {
                    append(record)?;
                }
            }
        }
    }
    finish(
        result.last_mut().ok_or("no members")?,
        &mut text,
        json,
        &mut budget,
    )?;
    Ok(result)
}

fn finish(m: &mut Member, text: &mut String, json: bool, budget: &mut usize) -> Result<()> {
    if json {
        if text.is_empty() {
            return Err("invalid JSON section".into());
        }
        // Replace the shorthand, charging only the larger of the two forms.
        let restored = settings::restore_bounded(text, *budget + text.len())?;
        charge(budget, restored.len().saturating_sub(text.len()))?;
        *text = restored;
    }
    flush(m, text);
    if m.parts.is_empty() {
        m.parts.push(Part::Text(String::new()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str) -> Vec<Member> {
        vec![Member {
            name: "file".into(),
            parts: vec![Part::Text(text.into())],
        }]
    }

    #[test]
    fn exact_pack_limit_includes_trailer() {
        let expected = format!("{HEADER}@F file\n{TRAILER}");
        assert_eq!(
            encode_bounded(sample(""), expected.len()).unwrap(),
            expected
        );
        assert!(encode_bounded(sample(""), expected.len() - 1).is_err());
        assert!(decode_bounded(&expected, expected.len() - 1).is_err());
    }

    #[test]
    fn same_budget_for_encode_and_decode_of_lines_and_settings() {
        for text in [
            "some repeated line\n".repeat(100),
            settings::restore("a=100*\"value\"\n").unwrap(),
        ] {
            let packed = encode_bounded(sample(&text), text.len()).unwrap();
            assert!(packed.len() < text.len());
            assert_eq!(decode_bounded(&packed, text.len()).unwrap(), sample(&text));
            assert!(decode_bounded(&packed, text.len() - 1).is_err());
            assert!(encode_bounded(sample(&text), text.len() - 1).is_err());
        }
    }

    #[test]
    fn rejects_excess_table_entries_even_when_unused() {
        let mut body = String::from(HEADER);
        for i in 0..=MAX_SYMBOLS {
            writeln!(body, "@L {i} x").unwrap();
        }
        assert!(decode(&format!("{body}@F f\n{TRAILER}")).is_err());
    }

    #[test]
    fn member_limit_includes_empty_members_and_json() {
        let mut body = String::from(HEADER);
        for i in 0..MAX_MEMBERS {
            writeln!(body, "@F {i}").unwrap();
        }
        assert_eq!(
            decode(&format!("{body}{TRAILER}")).unwrap().len(),
            MAX_MEMBERS
        );
        assert!(decode(&format!("{body}@J extra\na=[]\n{TRAILER}")).is_err());
    }
}
