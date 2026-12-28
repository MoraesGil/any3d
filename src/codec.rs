use crate::{LIMIT, Member, Part, Result, append, mesh::Group};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

const HEADER: &str = "3MF-PROPS/1\n@F file | @J JSON file, key=value, n*string repeats in array | @L line | @= line IDs | @+ fragment | @@ literal @\n@D attributes | @V vertices | @T triangles | count then symbol+length runs from index 0 (- absent)\n";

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

pub fn encode(mut members: Vec<Member>) -> Result<String> {
    let mut json = HashSet::new();
    for member in &mut members {
        if let [Part::Text(s)] = member.parts.as_mut_slice()
            && let Some(packed) = crate::settings::compact(s)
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
                    if line.ends_with('\n') && line.len() >= 12 {
                        *lines.entry(line).or_default() += 1;
                    }
                }
            }
            Part::Group(g) => {
                for (_, a) in &g.runs {
                    if !a.is_empty() {
                        *attrs.entry(a.as_str()).or_default() += 1;
                    }
                }
            }
        }
    }
    let mut out = String::from(HEADER);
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
                                out.push_str("@=");
                                pending = true;
                            }
                            write!(out, " {id}")?;
                        } else {
                            if pending {
                                out.push('\n');
                                pending = false;
                            }
                            if !line.ends_with('\n') {
                                writeln!(out, "@+{line}")?;
                            } else {
                                if line.starts_with('@') {
                                    out.push('@');
                                }
                                out.push_str(line);
                            }
                        }
                    }
                    if pending {
                        out.push('\n');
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
                    out.push('\n');
                }
            }
            if out.len() > LIMIT {
                return Err("pack too large".into());
            }
        }
    }
    out.push_str("@END\n");
    Ok(out)
}

fn parse_group(line: &str, dict: &HashMap<&str, &str>, budget: &mut usize) -> Result<Group> {
    let (count, mut runs) = line[3..].split_once(' ').ok_or("missing runs")?;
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
        *budget = budget
            .checked_sub(a.len() + 32)
            .ok_or("run data too large")?;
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
    let body = src
        .strip_prefix(HEADER)
        .and_then(|s| s.strip_suffix("@END\n"))
        .ok_or("invalid props header or trailer")?;
    let mut dict = HashMap::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut names = HashSet::new();
    let mut json = HashSet::new();
    let mut result: Vec<Member> = Vec::new();
    let mut text = String::new();
    let mut budget = LIMIT;
    for record in body.split_inclusive('\n') {
        let line = record.strip_suffix('\n').ok_or("truncated record")?;
        if let Some(name) = line
            .strip_prefix("@F ")
            .or_else(|| line.strip_prefix("@J "))
        {
            if line.starts_with("@J ") {
                json.insert(name);
            }
            if name.is_empty() || !names.insert(name) {
                return Err("empty or duplicate member".into());
            }
            if let Some(m) = result.last_mut() {
                flush(m, &mut text);
            }
            result.push(Member {
                name: name.to_owned(),
                parts: Vec::new(),
            });
        } else if let Some(entry) = line.strip_prefix("@D ") {
            let (id, value) = entry.split_once(' ').ok_or("bad attribute")?;
            if id != symbol(dict.len()) || value.is_empty() || !result.is_empty() {
                return Err("invalid attribute ID".into());
            }
            dict.insert(id, value);
        } else if let Some(entry) = record.strip_prefix("@L ") {
            let (id, value) = entry.split_once(' ').ok_or("bad line")?;
            if id.parse::<usize>()? != lines.len() || !result.is_empty() {
                return Err("invalid line ID".into());
            }
            lines.push(value);
        } else {
            let m = result.last_mut().ok_or("missing member")?;
            if line.starts_with("@T ") || line.starts_with("@V ") {
                flush(m, &mut text);
                m.parts
                    .push(Part::Group(parse_group(line, &dict, &mut budget)?));
            } else {
                let before = text.len();
                if let Some(seq) = line.strip_prefix("@= ") {
                    for id in seq.split(' ') {
                        append(
                            &mut text,
                            lines.get(id.parse::<usize>()?).ok_or("unknown line ID")?,
                        )?;
                    }
                } else if let Some(frag) = line.strip_prefix("@+") {
                    append(&mut text, frag)?;
                } else if record.starts_with("@@") {
                    append(&mut text, &record[1..])?;
                } else if line.starts_with('@') {
                    return Err("unknown command".into());
                } else {
                    append(&mut text, record)?;
                }
                budget = budget
                    .checked_sub(text.len() - before)
                    .ok_or("decoded data too large")?;
            }
        }
    }
    flush(result.last_mut().ok_or("no members")?, &mut text);
    for m in &mut result {
        if json.contains(m.name.as_str()) {
            let [Part::Text(text)] = m.parts.as_mut_slice() else {
                return Err("invalid JSON section".into());
            };
            let restored = crate::settings::restore(text)?;
            budget = budget
                .checked_sub(restored.len().saturating_sub(text.len()))
                .ok_or("decoded settings too large")?;
            *text = restored;
        }
        if m.parts.is_empty() {
            m.parts.push(Part::Text(String::new()));
        }
    }
    Ok(result)
}
