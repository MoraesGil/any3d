//! Export indexed mesh data in local coordinates. Geometry never enters stdout.
//! A mesh identity is a member path plus an object ID, not an ID alone.
use crate::{
    LIMIT, Result,
    catalog::{self, Mesh, Visitor},
    publish,
};
use quick_xml::{escape::unescape, events::BytesStart};
use std::{
    collections::HashMap,
    io::{BufWriter, Write},
    path::Path,
};

#[derive(Default)]
struct Selection<'a> {
    member: Option<&'a str>,
    object: Option<u32>,
    crc: Option<u32>,
}

impl<'a> Selection<'a> {
    fn parse(args: &'a [String], allow_crc: bool) -> Result<Self> {
        let mut s = Self::default();
        for pair in args.chunks(2) {
            let [flag, value] = pair else {
                return Err("missing geometry option value".into());
            };
            match flag.as_str() {
                "--member" if s.member.is_none() && !value.is_empty() => s.member = Some(value),
                "--object" if s.object.is_none() => {
                    s.object = Some(
                        value
                            .parse::<u32>()
                            .ok()
                            .filter(|id| *id != 0)
                            .ok_or("expected a positive object ID")?,
                    );
                }
                "--expected-crc32" if allow_crc && s.crc.is_none() => {
                    s.crc = Some(value.parse().map_err(|_| "expected a decimal CRC32")?);
                }
                _ => return Err("invalid or duplicate geometry option".into()),
            }
        }
        if s.crc.is_some() && s.member.is_none() && s.object.is_none() {
            return Err("a CRC requires --member or --object".into());
        }
        Ok(s)
    }
}

// The catalog has validated a finite decimal. Keep the original significant
// digits, including ones beyond f64 precision, while accepting XML forms such
// as +01, .2 and 1. that are not valid JSON number spellings.
fn number(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let value = unescape(value).map_err(|_| "invalid coordinate entity")?;
    let s = value.trim();
    let magnitude = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (base, exp) = magnitude.split_once(['e', 'E']).unwrap_or((magnitude, "0"));
    let (whole, fraction) = base.split_once('.').unwrap_or((base, ""));
    let whole = whole.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    if whole.is_empty() && fraction.is_empty() {
        out.extend_from_slice(b"0.0");
        return Ok(());
    }
    if s.starts_with('-') {
        out.push(b'-');
    }
    if exp == "0" {
        out.extend_from_slice(if whole.is_empty() {
            b"0"
        } else {
            whole.as_bytes()
        });
        out.push(b'.');
        out.extend_from_slice(if fraction.is_empty() {
            b"0"
        } else {
            fraction.as_bytes()
        });
        return Ok(());
    }
    let exponent = exp.parse::<i32>().map_err(|_| "invalid decimal exponent")?;
    let all = format!("{whole}{fraction}");
    let significant = all.trim_start_matches('0');
    let leading = all.len() - significant.len();
    let position = whole.len() as i64 + i64::from(exponent) - leading as i64;
    let significant = significant.trim_end_matches('0');
    // Bound expansion even for exponents that would underflow a float.
    if position < -4096 || position > significant.len() as i64 + 4096 {
        return Err("coordinate exponent exceeds limit".into());
    }
    let mut digits = significant.bytes();
    if position <= 0 {
        out.extend_from_slice(b"0.");
        out.extend(std::iter::repeat_n(b'0', (-position) as usize));
        out.extend(digits);
    } else {
        let n = position as usize;
        out.extend(digits.by_ref().take(n));
        let len = significant.len();
        if n >= len {
            out.extend(std::iter::repeat_n(b'0', n - len));
            out.extend_from_slice(b".0");
        } else {
            out.push(b'.');
            out.extend(digits);
        }
    }
    Ok(())
}

// Keep sparse attributes associated with their original zero-based indices.
fn extras(out: &mut Vec<u8>, index: usize, tag: &BytesStart<'_>, core: [&str; 3]) -> Result<()> {
    let mut first = true;
    for attr in tag.attributes() {
        let attr = attr.map_err(|_| "invalid mesh attributes")?;
        let key = attr.key.as_ref();
        if core.contains(&key) {
            continue;
        }
        if first {
            if !out.is_empty() {
                out.push(b',');
            }
            write!(out, "\"{index}\":{{")?;
            first = false;
        } else {
            out.push(b',');
        }
        serde_json::to_writer(&mut *out, key)?;
        out.push(b':');
        let value = unescape(attr.value.as_ref()).map_err(|_| "invalid attribute entity")?;
        serde_json::to_writer(&mut *out, &value)?;
    }
    if !first {
        out.push(b'}');
    }
    Ok(())
}

#[derive(Default, PartialEq)]
struct Rows {
    vertices: Vec<u8>,
    triangles: Vec<u8>,
    vertex_attrs: Vec<u8>,
    triangle_attrs: Vec<u8>,
}

// One reference, consumed as the second input is read. ZIP order and
// object declaration order can change without changing a local mesh.
type Reference = HashMap<(String, u32), (String, Rows)>;
enum Target<'a> {
    Json(&'a mut dyn Write),
    Record(&'a mut Reference),
    Compare(&'a mut Reference),
}

struct Export<'a> {
    target: Target<'a>,
    selection: &'a Selection<'a>,
    remaining: usize,
    count: usize,
    rows: Rows,
}

impl Export<'_> {
    fn check_size(&self) -> Result<()> {
        let r = &self.rows;
        if r.vertices.len() + r.triangles.len() + r.vertex_attrs.len() + r.triangle_attrs.len()
            > self.remaining
        {
            return Err("geometry exceeds 512 MiB, select a member or object".into());
        }
        Ok(())
    }

    fn emit(&mut self, bytes: &[u8]) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or("geometry output exceeds limit")?;
        if let Target::Json(out) = &mut self.target {
            out.write_all(bytes)?;
        }
        Ok(())
    }
}

impl Visitor for Export<'_> {
    fn begin(&mut self, object: u32) -> Result<bool> {
        if let Some(id) = self.selection.object {
            if id != object {
                return Ok(false);
            }
            if self.count > 0 {
                return Err("ambiguous object ID, specify --member".into());
            }
        }
        Ok(true)
    }

    fn vertex(&mut self, index: usize, tag: &BytesStart<'_>) -> Result<()> {
        let out = &mut self.rows.vertices;
        if index != 0 {
            out.push(b',');
        }
        out.push(b'[');
        for (i, key) in ["x", "y", "z"].iter().enumerate() {
            if i != 0 {
                out.push(b',');
            }
            let a = tag
                .try_get_attribute(key)
                .map_err(|_| "invalid vertex attribute")?
                .ok_or("missing vertex coordinate")?;
            number(out, a.value.as_ref())?;
        }
        out.push(b']');
        if matches!(self.target, Target::Json(_)) {
            extras(&mut self.rows.vertex_attrs, index, tag, ["x", "y", "z"])?;
        }
        self.check_size()
    }

    fn triangle(&mut self, index: usize, indices: [usize; 3], tag: &BytesStart<'_>) -> Result<()> {
        if index != 0 {
            self.rows.triangles.push(b',');
        }
        serde_json::to_writer(&mut self.rows.triangles, &indices)?;
        if matches!(self.target, Target::Json(_)) {
            extras(
                &mut self.rows.triangle_attrs,
                index,
                tag,
                ["v1", "v2", "v3"],
            )?;
        }
        self.check_size()
    }

    fn finish(
        &mut self,
        member: &str,
        crc: u32,
        object: u32,
        unit: &str,
        _stats: &Mesh,
    ) -> Result<()> {
        if self.selection.crc.is_some_and(|expected| expected != crc) {
            return Err("model member changed, refresh the mesh catalog".into());
        }
        if self.rows.vertices.is_empty() || self.rows.triangles.is_empty() {
            return Err("selected mesh has no vertices or triangles".into());
        }
        let rows = std::mem::take(&mut self.rows);
        if matches!(self.target, Target::Json(_)) {
            if self.count > 0 {
                self.emit(b",")?;
            }
            self.emit(b"{\"member\":")?;
            self.emit(&serde_json::to_vec(member)?)?;
            self.emit(format!(",\"object\":{object},\"unit\":\"{unit}\",\"expected_crc32\":{crc},\"vertices\":[").as_bytes())?;
            self.emit(&rows.vertices)?;
            self.emit(b"],\"triangles\":[")?;
            self.emit(&rows.triangles)?;
            self.emit(b"],\"vertex_attributes\":{")?;
            self.emit(&rows.vertex_attrs)?;
            self.emit(b"},\"triangle_attributes\":{")?;
            self.emit(&rows.triangle_attrs)?;
            self.emit(b"}}")?;
        } else {
            let size = member.len()
                + unit.len()
                + rows.vertices.len()
                + rows.triangles.len()
                + size_of::<((String, u32), (String, Rows))>();
            self.remaining = self
                .remaining
                .checked_sub(size)
                .ok_or("geometry comparison exceeds limit")?;
            let key = (member.to_owned(), object);
            match &mut self.target {
                Target::Record(map) => {
                    map.insert(key, (unit.to_owned(), rows));
                }
                Target::Compare(map) => {
                    let (old_unit, old) = map.remove(&key).ok_or("mesh identity differs")?;
                    if old_unit != unit {
                        return Err("mesh units differ".into());
                    }
                    if old.vertices != rows.vertices {
                        return Err("vertex coordinates differ".into());
                    }
                    if old.triangles != rows.triangles {
                        return Err("triangle indices differ".into());
                    }
                }
                Target::Json(_) => unreachable!(),
            }
        }
        self.count += 1;
        Ok(())
    }
}

fn export<'a>(input: &Path, selection: &'a Selection<'a>, target: Target<'a>) -> Result<usize> {
    let mut export = Export {
        target,
        selection,
        remaining: LIMIT,
        count: 0,
        rows: Rows::default(),
    };
    export.emit(b"{\"space\":\"local\",\"meshes\":[")?;
    catalog::scan(input, selection.member, &mut export)?;
    if export.count == 0 {
        return Err("no matching mesh, select a mesh object from 'meshes'".into());
    }
    export.emit(b"]}")?;
    if let Target::Json(out) = export.target {
        out.flush()?;
    }
    Ok(export.count)
}

pub fn save(input: &Path, output: &Path, args: &[String]) -> Result<()> {
    let selection = Selection::parse(args, true)?;
    publish::write(output, |file| {
        export(input, &selection, Target::Json(&mut BufWriter::new(file)))?;
        Ok(())
    })
}

pub fn verify(a: &Path, b: &Path, args: &[String]) -> Result<()> {
    let selection = Selection::parse(args, false)?;
    let mut reference = Reference::new();
    let count = export(a, &selection, Target::Record(&mut reference))?;
    export(b, &selection, Target::Compare(&mut reference))?;
    if !reference.is_empty() {
        return Err("missing mesh in second project".into());
    }
    println!(
        "Local geometry match: {count} meshes (excludes transforms, paint and other attributes)"
    );
    Ok(())
}
