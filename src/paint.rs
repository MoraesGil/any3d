//! Paint only whole triangles matching an explicit brush and source color.
//! Keep the original XML bytes outside the paint_color attribute.
use crate::{LIMIT, Result};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Brush {
    member: String,
    object: u32,
    expected_crc32: u32,
    from: String,
    to: String,
    axes: String,
    polygons: Vec<Vec<[f64; 2]>>,
}

impl Brush {
    fn axes(&self) -> Result<[usize; 2]> {
        match &self.axes[..] {
            "xy" => Ok([0, 1]),
            "xz" => Ok([0, 2]),
            "yz" => Ok([1, 2]),
            _ => Err("axes must be xy, xz or yz".into()),
        }
    }
    fn validate(&self) -> Result<()> {
        self.axes()?;
        if !self.member.starts_with("3D/") || !self.member.ends_with(".model") || self.object == 0 {
            return Err("expected a 3D/*.model member and a positive object ID".into());
        }
        for token in [&self.from, &self.to] {
            if !matches!(token.as_str(), "inherit" | "4" | "8" | "0C" | "1C") {
                return Err(
                    "only inherit and unsplit paint tokens 4, 8, 0C, 1C are supported".into(),
                );
            }
        }
        if self.from == self.to
            || self.polygons.is_empty()
            || self
                .polygons
                .iter()
                .any(|p| p.len() < 3 || p.iter().flatten().any(|x| !x.is_finite() || x.abs() > 1e9))
            || self.polygons.iter().map(Vec::len).sum::<usize>() > 1024
        {
            return Err("invalid paint mask".into());
        }
        Ok(())
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        self.polygons.iter().any(|poly| {
            let mut inside = false;
            let mut last = poly[poly.len() - 1];
            for &[u, v] in poly {
                let [p, q] = last;
                if (v > y) != (q > y) && x < (p - u) * (y - v) / (q - v) + u {
                    inside = !inside;
                }
                last = [u, v];
            }
            inside
        })
    }
}

fn coordinates<T: std::str::FromStr>(e: &BytesStart<'_>, keys: [&str; 3]) -> Result<[T; 3]> {
    let mut out = [None, None, None];
    for attr in e.attributes() {
        let a = attr?;
        if let Some(i) = keys.iter().position(|k| *k == a.key.as_ref()) {
            out[i] = Some(
                a.value
                    .parse()
                    .map_err(|_| "invalid mesh coordinate or index")?,
            );
        }
    }
    let [x, y, z] = out;
    Ok([
        x.ok_or("missing coordinate")?,
        y.ok_or("missing coordinate")?,
        z.ok_or("missing coordinate")?,
    ])
}

// Ignore paint-like text inside quoted values of other attributes.
fn attribute_offset(tag: &str, needle: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in tag.bytes().enumerate() {
        if let Some(q) = quote {
            if q == c {
                quote = None;
            }
        } else if c == b'"' || c == b'\'' {
            quote = Some(c);
        } else if c == b' ' && tag[i..].starts_with(needle) {
            return Some(i);
        }
    }
    None
}

fn patch(src: &str, b: &Brush) -> Result<(String, usize)> {
    let [i, j] = b.axes()?;
    let body = src.strip_prefix('\u{feff}').unwrap_or(src);
    let off = src.len() - body.len();
    let mut reader = Reader::from_str(body);
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut active = false;
    let mut found = false;
    let mut seen_mesh = false;
    let mut prev = 0;
    let mut count = 0;
    let mut output = String::with_capacity(src.len());
    let target = b.object.to_string();
    let needle = format!(" paint_color=\"{}\"", b.from);
    let replacement = if b.to == "inherit" {
        String::new()
    } else {
        format!(" paint_color=\"{}\"", b.to)
    };
    let mut stack = Vec::new();
    loop {
        let start = off + reader.buffer_position() as usize;
        let event = reader.read_event()?;
        let end = off + reader.buffer_position() as usize;
        match event {
            Event::Start(e) => {
                let name = e.name().as_ref().to_owned();
                if name == "object" {
                    if active {
                        return Err("nested object".into());
                    }
                    active = e
                        .try_get_attribute("id")?
                        .is_some_and(|a| a.value == target);
                    if active && found {
                        return Err("duplicate object ID".into());
                    }
                    found |= active;
                }
                if stack.len() >= 256 {
                    return Err("XML nesting limit exceeded".into());
                }
                if active && name == "mesh" {
                    if seen_mesh {
                        return Err("multiple meshes per object".into());
                    }
                    seen_mesh = true;
                }
                if active && matches!(name.as_str(), "vertex" | "triangle") {
                    return Err("expected self-closing mesh elements".into());
                }
                stack.push(name);
            }
            Event::End(e) => {
                if e.name().as_ref() == "object" {
                    active = false;
                }
                stack.pop().ok_or("unexpected XML end")?;
            }
            Event::Empty(e)
                if active
                    && e.name().as_ref() == "vertex"
                    && stack.last().is_some_and(|k| k == "vertices") =>
            {
                if vertices.len() >= 4_000_000 {
                    return Err("too many vertices".into());
                }
                let v = coordinates::<f64>(&e, ["x", "y", "z"])?;
                if v.iter().any(|x| !x.is_finite() || x.abs() > 1e9) {
                    return Err("invalid vertex".into());
                }
                vertices.push(v);
            }
            Event::Empty(e)
                if active
                    && e.name().as_ref() == "triangle"
                    && stack.last().is_some_and(|k| k == "triangles") =>
            {
                let current = e.try_get_attribute("paint_color")?;
                let selected = match &current {
                    None => b.from == "inherit",
                    Some(a) => b.from != "inherit" && a.value == b.from,
                };
                if !selected {
                    continue;
                }
                let [a, c, d] = coordinates::<usize>(&e, ["v1", "v2", "v3"])?;
                if a.max(c).max(d) >= vertices.len() {
                    return Err("triangle index out of bounds".into());
                }
                let center =
                    |axis: usize| (vertices[a][axis] + vertices[c][axis] + vertices[d][axis]) / 3.0;
                if !b.contains(center(i), center(j)) {
                    continue;
                }
                let original = src.get(start..end).ok_or("invalid XML byte boundaries")?;
                let (at, len) = if current.is_none() {
                    (
                        original
                            .strip_suffix("/>")
                            .ok_or("expected empty element")?
                            .len(),
                        0,
                    )
                } else {
                    (
                        attribute_offset(original, &needle)
                            .ok_or("unsupported paint attribute syntax")?,
                        needle.len(),
                    )
                };
                output.push_str(&src[prev..start + at]);
                output.push_str(&replacement);
                prev = start + at + len;
                count += 1;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() || !seen_mesh || count == 0 {
        return Err("invalid target or empty selection".into());
    }
    output.push_str(&src[prev..]);
    Ok((output, count))
}

pub fn paint(input: &Path, plan: &Path, output: &Path) -> Result<()> {
    let mut payload = Vec::new();
    File::open(plan)?.take(262145).read_to_end(&mut payload)?;
    if payload.len() > 262144 {
        return Err("plan exceeds 256 KiB".into());
    }
    let brushes: Vec<Brush> = serde_json::from_slice(&payload)?;
    if brushes.is_empty() || brushes.len() > 64 {
        return Err("expected 1 to 64 brushes".into());
    }
    let mut names = HashSet::new();
    for b in &brushes {
        b.validate()?;
        if !names.insert(&b.member) {
            return Err("one brush per model member".into());
        }
    }
    let mut zip = crate::archive::open(input)?;
    let mut seen = HashSet::new();
    let mut budget = LIMIT as u64;
    let mut compressed = LIMIT as u64;
    for n in 0..zip.len() {
        let f = zip.by_index(n)?;
        let name = std::str::from_utf8(f.name_raw())?;
        let lower = name.to_ascii_lowercase();
        if lower.contains(".gcode")
            || lower.ends_with(".bgcode")
            || lower.starts_with("_xmlsignatures/")
        {
            return Err("use an unsigned, unsliced project".into());
        }
        if name.contains(['\\', ':'])
            || name.chars().any(char::is_control)
            || name.starts_with('/')
            || name
                .strip_suffix('/')
                .unwrap_or(name)
                .split('/')
                .any(|p| matches!(p, "" | "." | ".."))
            || f.is_symlink()
            || !seen.insert(name.to_owned())
        {
            return Err("unsafe or duplicate ZIP path".into());
        }
        budget = budget
            .checked_sub(f.size())
            .ok_or("expanded ZIP exceeds limit")?;
        compressed = compressed
            .checked_sub(f.compressed_size())
            .ok_or("compressed ZIP entries exceed limit")?;
    }
    if !seen.contains("3D/3dmodel.model")
        || !seen.contains("[Content_Types].xml")
        || brushes.iter().any(|b| !seen.contains(&b.member))
    {
        return Err("missing project member".into());
    }
    let mut changed = 0;
    crate::publish::write(output, |dest| {
        let mut writer = ZipWriter::new(&mut *dest);
        writer.set_raw_comment(zip.comment().to_vec().into_boxed_slice())?;
        for n in 0..zip.len() {
            let f = zip.by_index(n)?;
            let Some(b) = brushes.iter().find(|b| b.member.as_bytes() == f.name_raw()) else {
                writer.raw_copy_file(f)?;
                continue;
            };
            if f.crc32() != b.expected_crc32 {
                return Err("model member changed; refresh the mask".into());
            }
            let mut options = SimpleFileOptions::default().compression_method(f.compression());
            if let Some(time) = f.last_modified() {
                options = options.last_modified_time(time);
            }
            if let Some(mode) = f.unix_mode() {
                options = options.unix_permissions(mode & 0o777);
            }
            let mut text = String::new();
            let len = f.size();
            if f.take(len + 1).read_to_string(&mut text)? as u64 != len {
                return Err("wrong member size".into());
            }
            let (xml, count) = patch(&text, b)?;
            budget = (budget + len)
                .checked_sub(xml.len() as u64)
                .ok_or("output exceeds limit")?;
            writer.start_file(b.member.as_str(), options)?;
            writer.write_all(xml.as_bytes())?;
            changed += count;
        }
        let file = writer.finish()?;
        file.sync_all()?;
        let mut check = ZipArchive::new(file)?;
        if check.len() != zip.len() {
            return Err("incomplete ZIP".into());
        }
        let mut remaining = LIMIT as u64;
        for n in 0..check.len() {
            let part = check.by_index(n)?;
            let len = part.size();
            remaining = remaining.checked_sub(len).ok_or("output exceeds limit")?;
            if std::io::copy(&mut part.take(len + 1), &mut std::io::sink())? != len {
                return Err("truncated ZIP".into());
            }
        }
        Ok(())
    })?;
    println!(
        "{changed} triangles repainted across {} members",
        brushes.len()
    );
    Ok(())
}
