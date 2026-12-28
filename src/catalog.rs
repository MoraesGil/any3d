use crate::{LIMIT, Result, append};
use quick_xml::escape::unescape;
use quick_xml::{
    events::{BytesStart, Event},
    name::{Namespace, ResolveResult},
    reader::NsReader,
};
use serde_json::json;
use std::{collections::HashSet, io::Read, path::Path};

const CORE: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";

#[derive(Default)]
pub(crate) struct Mesh {
    vertex_list: bool,
    triangle_list: bool,
    vertices: usize,
    triangles: usize,
    max_vertex_index: Option<usize>,
    bounds: Option<([f64; 3], [f64; 3])>,
    colors: [usize; 6],
}

impl Mesh {
    fn vertex(&mut self, e: &BytesStart<'_>) -> Result<()> {
        let mut point = [f64::NAN; 3];
        for attr in e.attributes() {
            let attr = attr.map_err(|_| "invalid vertex attributes")?;
            if let Some(i) = ["x", "y", "z"]
                .iter()
                .position(|&key| key == attr.key.as_ref())
            {
                point[i] = unescape(attr.value.as_ref())
                    .map_err(|_| "invalid vertex entity")?
                    .trim()
                    .parse()
                    .map_err(|_| "invalid vertex coordinate")?;
            }
        }
        if !point.iter().all(|n| n.is_finite()) {
            return Err("missing or non-finite vertex coordinate".into());
        }
        let (min, max) = self.bounds.get_or_insert((point, point));
        for i in 0..3 {
            min[i] = min[i].min(point[i]);
            max[i] = max[i].max(point[i]);
        }
        self.vertices += 1;
        Ok(())
    }

    fn triangle(&mut self, e: &BytesStart<'_>) -> Result<[usize; 3]> {
        let mut indices = [0; 3];
        let mut color = 4;
        let mut index_count = 0;
        for attr in e.attributes() {
            let attr = attr.map_err(|_| "invalid triangle attributes")?;
            match attr.key.as_ref() {
                "paint_color" => {
                    color = match unescape(attr.value.as_ref())
                        .map_err(|_| "invalid paint entity")?
                        .as_ref()
                    {
                        "4" => 0,
                        "8" => 1,
                        "0C" => 2,
                        "1C" => 3,
                        _ => 5,
                    }
                }
                "v1" | "v2" | "v3" => {
                    let index = unescape(attr.value.as_ref())
                        .map_err(|_| "invalid index entity")?
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| "invalid triangle vertex index")?;
                    self.max_vertex_index = self.max_vertex_index.max(Some(index));
                    let slot = match attr.key.as_ref() {
                        "v1" => 0,
                        "v2" => 1,
                        _ => 2,
                    };
                    indices[slot] = index;
                    index_count += 1;
                }
                _ => {}
            }
        }
        if index_count != 3 {
            return Err("missing triangle vertex index".into());
        }
        self.colors[color] += 1;
        self.triangles += 1;
        Ok(indices)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Node {
    Model,
    Resources,
    Object,
    Mesh,
    Vertices,
    Triangles,
    Other,
}

/// Both views use the same namespace, object and index validation.
/// The default callbacks keep the summary path free of geometry buffers.
pub(crate) trait Visitor {
    fn begin(&mut self, _object: u32) -> Result<bool> {
        Ok(true)
    }
    fn vertex(&mut self, _index: usize, _tag: &BytesStart<'_>) -> Result<()> {
        Ok(())
    }
    fn triangle(
        &mut self,
        _index: usize,
        _indices: [usize; 3],
        _tag: &BytesStart<'_>,
    ) -> Result<()> {
        Ok(())
    }
    fn finish(
        &mut self,
        member: &str,
        crc: u32,
        object: u32,
        unit: &str,
        stats: &Mesh,
    ) -> Result<()>;
}

// Visit the entire attribute list so a second id/unit cannot be hidden
// behind an earlier match. This is only needed for object and model headers.
fn attribute(tag: &BytesStart<'_>, key: &str) -> Result<Option<String>> {
    let mut value = None;
    for a in tag.attributes() {
        let a = a.map_err(|_| "invalid or duplicate XML attribute")?;
        if a.key.as_ref() == key {
            value = Some(
                unescape(a.value.as_ref())
                    .map_err(|_| "invalid XML entity")?
                    .into_owned(),
            );
        }
    }
    Ok(value)
}

fn model(xml: &str, member: &str, crc: u32, visitor: &mut impl Visitor) -> Result<()> {
    use Node::*;
    let mut reader = NsReader::from_str(xml.trim_start_matches('\u{feff}'));
    reader.config_mut().expand_empty_elements = true;
    let mut stack = Vec::new();
    let mut root_seen = false;
    let mut legacy_unqualified = false;
    let mut unit = "millimeter";
    let mut ids = HashSet::new();
    let mut object = 0u32;
    let mut mesh_seen = false;
    let mut stats = self::Mesh::default();
    let mut selected = false;
    loop {
        let (ns, event) = reader
            .read_resolved_event()
            .map_err(|_| "invalid model XML")?;
        match event {
            Event::Start(e) => {
                if stack.len() >= 256 {
                    return Err("model nesting limit exceeded".into());
                }
                if !root_seen {
                    legacy_unqualified = matches!(ns, ResolveResult::Unbound);
                }
                let core = matches!(ns, ResolveResult::Bound(Namespace(CORE)))
                    || (legacy_unqualified && matches!(ns, ResolveResult::Unbound));
                let tag = e.local_name();
                let node = match (stack.last(), tag.as_ref(), core) {
                    (None, "model", true) if !root_seen => {
                        root_seen = true;
                        if let Some(attr) = attribute(&e, "unit")? {
                            unit = match attr.as_str() {
                                "micron" => "micron",
                                "millimeter" => "millimeter",
                                "centimeter" => "centimeter",
                                "inch" => "inch",
                                "foot" => "foot",
                                "meter" => "meter",
                                _ => return Err("unsupported model unit".into()),
                            };
                        }
                        Model
                    }
                    (None, _, _) => return Err("invalid model root".into()),
                    (Some(Model), "resources", true) => Resources,
                    (Some(Resources), "object", true) => {
                        object = attribute(&e, "id")?
                            .ok_or("missing object id")?
                            .trim()
                            .parse()
                            .map_err(|_| "invalid object id")?;
                        if object == 0 || !ids.insert(object) {
                            return Err("invalid or duplicate object id".into());
                        }
                        mesh_seen = false;
                        Object
                    }
                    (Some(Object), "mesh", true) => {
                        if mesh_seen {
                            return Err("multiple meshes in one object".into());
                        }
                        mesh_seen = true;
                        selected = visitor.begin(object)?;
                        stats = self::Mesh::default();
                        Mesh
                    }
                    (Some(Mesh), "vertices", true) if selected => {
                        if stats.vertex_list {
                            return Err("duplicate vertex list".into());
                        }
                        stats.vertex_list = true;
                        Vertices
                    }
                    (Some(Mesh), "triangles", true) if selected => {
                        if stats.triangle_list {
                            return Err("duplicate triangle list".into());
                        }
                        stats.triangle_list = true;
                        Triangles
                    }
                    (Some(Vertices), "vertex", true) if selected => {
                        stats.vertex(&e)?;
                        visitor.vertex(stats.vertices - 1, &e)?;
                        Other
                    }
                    (Some(Triangles), "triangle", true) if selected => {
                        let indices = stats.triangle(&e)?;
                        visitor.triangle(stats.triangles - 1, indices, &e)?;
                        Other
                    }
                    _ => Other,
                };
                stack.push(node);
            }
            Event::End(_) => {
                if stack.pop().ok_or("unexpected closing tag")? == Mesh && selected {
                    if stats.max_vertex_index.is_some_and(|i| i >= stats.vertices) {
                        return Err("triangle vertex index outside mesh".into());
                    }
                    visitor.finish(member, crc, object, unit, &stats)?;
                    selected = false;
                }
            }
            Event::DocType(_) => return Err("model XML contains a DTD".into()),
            Event::Eof if root_seen && stack.is_empty() => return Ok(()),
            Event::Eof => return Err("incomplete model XML".into()),
            _ => {}
        }
    }
}

impl Visitor for String {
    fn finish(
        &mut self,
        member: &str,
        crc: u32,
        object: u32,
        unit: &str,
        stats: &Mesh,
    ) -> Result<()> {
        let [four, eight, zero_c, one_c, inherit, complex] = stats.colors;
        let row = json!({
            "member":member, "expected_crc32":crc, "object":object, "unit":unit,
            "vertices":stats.vertices, "triangles":stats.triangles,
            "bbox":stats.bounds.map(|(min,max)| json!({"min":min,"max":max})),
            "paint_color":{"4":four,"8":eight,"0C":zero_c,"1C":one_c,"inherit":inherit,"complex":complex},
        });
        if !self.ends_with('[') {
            append(self, ",")?;
        }
        append(self, &row.to_string())
    }
}

pub fn meshes(input: &Path) -> Result<String> {
    let mut output = String::from("{\"meshes\":[");
    scan(input, None, &mut output)?;
    append(&mut output, "]}")?;
    Ok(output)
}

pub(crate) fn scan(input: &Path, selected: Option<&str>, visitor: &mut impl Visitor) -> Result<()> {
    let mut zip = crate::archive::open(input)?;
    let mut remaining = LIMIT;
    let mut names = HashSet::new();

    for i in 0..zip.len() {
        let file = zip
            .by_index_data(i)
            .map_err(|_| "cannot inspect ZIP member")?;
        let name = file.name().map_err(|_| "invalid model path")?;
        if file.is_dir() || !name.to_ascii_lowercase().ends_with(".model") {
            continue;
        }
        // A slicer may include punctuation in a part name. Names are opaque
        // archive keys. Never join them to an output directory.
        if name.contains('\\')
            || name.split('/').next().is_some_and(|p| p.contains(':'))
            || !names.insert(name.to_string())
            || name.chars().any(char::is_control)
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err("invalid model member path".into());
        }
        if selected.is_some_and(|path| path != name) {
            continue;
        }
        let name = name.into_owned();
        let file = zip.by_index(i).map_err(|_| "cannot open ZIP member")?;
        let size = file.size();
        let crc = file.crc32();
        if size > remaining as u64 {
            return Err("ZIP expansion limit exceeded".into());
        }
        let mut xml = String::new();
        file.take(size + 1)
            .read_to_string(&mut xml)
            .map_err(|_| "cannot decode model member")?;
        if xml.len() as u64 != size {
            return Err("incorrect model member size".into());
        }
        remaining -= xml.len();
        model(&xml, &name, crc, visitor)?;
    }
    Ok(())
}
