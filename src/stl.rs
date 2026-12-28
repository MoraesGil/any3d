//! Geometry-only STL import. STL has no unit declaration. Creation uses 1 unit = 1 mm.
use crate::{LIMIT, Result};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
    path::Path,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

// Bound memory independently of file length and of any untrusted header counts.
const MAX_ITEMS: usize = 2_000_000;
const MAX_LINE: u64 = 64 * 1024;
type Point = [f64; 3];

#[derive(Default)]
struct Mesh {
    points: Vec<Point>,
    faces: Vec<[u32; 3]>,
    degenerate: usize,
    attributes: usize,
    binary: bool,
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross([x, y, z]: Point, [a, b, c]: Point) -> Point {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

fn number(n: f64) -> Result<f64> {
    if !n.is_finite() || n.abs() > f32::MAX as f64 || (n != 0.0 && (n as f32) == 0.0) {
        return Err("STL value outside finite float32 range".into());
    }
    Ok(if n == 0.0 { 0.0 } else { n }) // canonicalize signed zero before indexing
}

// Keep indices stable in order of first use. Never weld nearby but distinct coordinates.
#[derive(Default)]
struct Builder {
    mesh: Mesh,
    ids: HashMap<[u64; 3], u32>,
}

impl Builder {
    fn add(&mut self, triangle: [Point; 3]) -> Result<()> {
        if self.mesh.faces.len() == MAX_ITEMS {
            return Err("STL exceeds 2000000 triangles".into());
        }
        let [a, b, c] = triangle;
        if cross(sub(b, a), sub(c, a)) == [0.0; 3] {
            self.mesh.degenerate += 1;
        }
        let mut face = [0; 3];
        for (idx, point) in face.iter_mut().zip(triangle) {
            let key = point.map(f64::to_bits);
            *idx = match self.ids.get(&key) {
                Some(&id) => id,
                None => {
                    let id = self.mesh.points.len();
                    if id == MAX_ITEMS {
                        return Err("STL exceeds 2000000 distinct vertices".into());
                    }
                    self.mesh.points.push(point);
                    self.ids.insert(key, id as u32);
                    id as u32
                }
            };
        }
        self.mesh.faces.push(face);
        Ok(())
    }

    fn binary(&mut self, mut reader: impl Read, count: u32) -> Result<()> {
        self.mesh.binary = true;
        for _ in 0..count {
            let mut row = [0; 50];
            reader.read_exact(&mut row)?;
            let mut xyz = [[0.0; 3]; 4]; // normal, then three vertices
            for (v, bytes) in xyz.iter_mut().flatten().zip(row.as_chunks::<4>().0) {
                *v = number(f32::from_le_bytes(*bytes) as f64)?;
            }
            let [_, a, b, c] = xyz;
            self.add([a, b, c])?;
            self.mesh.attributes += usize::from(row[48..] != [0, 0]);
        }
        if reader.read(&mut [0])? != 0 {
            return Err("trailing binary STL data".into());
        }
        Ok(())
    }

    fn ascii(&mut self, mut reader: impl BufRead) -> Result<()> {
        let mut line = String::new();
        let mut inside = false;
        let mut before = 0;
        let mut step = 0;
        let mut vertices = [[0.0; 3]; 3];
        let mut line_no = 0;
        loop {
            line.clear();
            let size = (&mut reader).take(MAX_LINE + 1).read_line(&mut line)?;
            if size == 0 {
                break;
            }
            line_no += 1;
            if size as u64 > MAX_LINE || line.contains('\0') {
                return Err("invalid ASCII STL line or line longer than 64 KiB".into());
            }
            if line_no == 1 && line.starts_with('\u{feff}') {
                line.drain(..3);
            }
            let mut words = line.split_ascii_whitespace();
            let Some(first) = words.next() else { continue };
            if !inside && first.eq_ignore_ascii_case("solid") {
                inside = true;
                before = self.mesh.faces.len();
                continue; // solid names are optional and never copied to the output
            }
            if inside && step == 0 && first.eq_ignore_ascii_case("endsolid") {
                if before == self.mesh.faces.len() {
                    return Err("empty STL solid".into());
                }
                inside = false;
                continue;
            }
            if !inside {
                return Err(format!("expected STL solid on line {line_no}").into());
            }
            // Tokens may wrap across lines. Exactly three vertices per facet.
            for token in std::iter::once(first).chain(words) {
                let keyword = match step {
                    0 => "facet",
                    1 => "normal",
                    5 => "outer",
                    6 => "loop",
                    7 | 11 | 15 => "vertex",
                    19 => "endloop",
                    20 => "endfacet",
                    _ => "",
                };
                if keyword.is_empty() {
                    let value = number(token.parse()?)?;
                    if step >= 8 {
                        vertices[(step - 8) / 4][(step - 8) % 4] = value;
                    }
                } else if !keyword.eq_ignore_ascii_case(token) {
                    return Err(format!("expected {keyword} on STL line {line_no}").into());
                }
                step += 1;
                if step == 21 {
                    self.add(vertices)?;
                    step = 0;
                }
            }
        }
        if inside {
            return Err("incomplete ASCII STL solid".into());
        }
        Ok(())
    }
}

fn load(path: &Path) -> Result<Mesh> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err("STL must be a regular file of at most 512 MiB".into());
    }
    let mut reader = BufReader::new(file);
    let mut stl = Builder::default();
    // A binary header may start with "solid". Prefer an exact record count and length.
    let mut header = [0; 84];
    if meta.len() >= 84 {
        reader.read_exact(&mut header)?;
    }
    let count = u32::from_le_bytes(header[80..].try_into()?);
    if meta.len() == 84 + 50 * u64::from(count) {
        stl.binary(reader, count)?;
    } else {
        reader.rewind()?;
        stl.ascii(reader.take(meta.len()))?;
    }
    if stl.mesh.faces.is_empty() {
        return Err("STL contains no triangles".into());
    }
    Ok(stl.mesh)
}

#[derive(Default)]
struct Topology {
    open: usize,
    non_manifold: usize,
    inconsistent: usize,
    volume6: f64,
}

fn topology(mesh: &Mesh) -> Topology {
    let mut result = Topology::default();
    let mut edges = Vec::with_capacity(3 * mesh.faces.len());
    let origin = mesh.points[0];
    for &[a, b, c] in &mesh.faces {
        for (i, j) in [(a, b), (b, c), (c, a)] {
            edges.push((i.min(j), i.max(j), i < j));
        }
        let [a, b, c] = [a, b, c].map(|i| sub(mesh.points[i as usize], origin));
        let v = cross(b, c);
        result.volume6 += a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
    }
    edges.sort_unstable();
    for group in edges.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
        match group {
            [_] => result.open += 1,
            [x, y] if x.2 == y.2 => result.inconsistent += 1,
            [_, _] => (),
            _ => result.non_manifold += 1,
        }
    }
    result
}

pub fn inspect(input: &Path) -> Result<String> {
    let mesh = load(input)?;
    let t = topology(&mesh);
    let mut min = mesh.points[0];
    let mut max = min;
    for point in &mesh.points {
        for i in 0..3 {
            min[i] = min[i].min(point[i]);
            max[i] = max[i].max(point[i]);
        }
    }
    let report = serde_json::json!({
        "format": "stl",
        "encoding": if mesh.binary { "binary" } else { "ascii" },
        "units": "unspecified",
        "triangles": mesh.faces.len(),
        "vertices": mesh.points.len(),
        "degenerate_triangles": mesh.degenerate,
        "triangles_with_attributes": mesh.attributes,
        "open_edges": t.open,
        "non_manifold_edges": t.non_manifold,
        "inconsistent_edges": t.inconsistent,
        "bbox": {"min": min, "max": max, "size": sub(max, min)},
    });
    Ok(serde_json::to_string_pretty(&report)? + "\n")
}

const TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>"#;
const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;
const START: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
<resources><object id="1" type="model"><mesh><vertices>
"#;
const END: &str = r#"</triangles></mesh></object></resources>
<build><item objectid="1"/></build></model>"#;

fn write_package(file: File, mesh: &Mesh) -> Result<()> {
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in [("[Content_Types].xml", TYPES), ("_rels/.rels", RELS)] {
        zip.start_file(name, options)?;
        zip.write_all(data.as_bytes())?;
    }
    zip.start_file("3D/3dmodel.model", options)?;
    {
        let mut xml = BufWriter::new(&mut zip);
        xml.write_all(START.as_bytes())?;
        for [x, y, z] in &mesh.points {
            writeln!(xml, r#"<vertex x="{x}" y="{y}" z="{z}"/>"#)?;
        }
        writeln!(xml, "</vertices><triangles>")?;
        for [a, b, c] in &mesh.faces {
            writeln!(xml, r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#)?;
        }
        xml.write_all(END.as_bytes())?;
        xml.flush()?;
    }
    let file = zip.finish()?;
    file.sync_all()?;
    // Read back every generated entry through EOF, including ZIP CRC verification.
    let mut archive = ZipArchive::new(file)?;
    let mut budget = LIMIT as u64;
    for name in ["[Content_Types].xml", "_rels/.rels", "3D/3dmodel.model"] {
        let mut part = archive.by_name(name)?;
        budget = budget
            .checked_sub(part.size())
            .ok_or("3MF exceeds 512 MiB expanded")?;
        if io::copy(&mut part, &mut io::sink())? != part.size() {
            return Err("incomplete generated 3MF entry".into());
        }
    }
    Ok(())
}

pub fn create(input: &Path, output: &Path) -> Result<()> {
    let mesh = load(input)?;
    if mesh.degenerate != 0 {
        return Err("cannot create 3MF with degenerate triangles".into());
    }
    let t = topology(&mesh);
    if t.open + t.non_manifold + t.inconsistent != 0 {
        return Err(format!("3MF needs a closed, consistently oriented mesh ({} open, {} non-manifold, {} inconsistent edges)", t.open, t.non_manifold, t.inconsistent).into());
    }
    if t.volume6 <= 0.0 {
        return Err("3MF mesh has zero or negative signed volume".into());
    }
    let mut options = OpenOptions::new();
    options.create_new(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(output)?;
    if let Err(err) = write_package(file, &mesh) {
        let _ = fs::remove_file(output);
        return Err(err);
    }
    eprintln!("STL geometry imported at 1 unit = 1 mm. Names, normals and attributes are omitted.");
    Ok(())
}
