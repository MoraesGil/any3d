use crate::{LIMIT, Result, append};
use quick_xml::{
    events::{BytesStart, Event},
    name::{Namespace, ResolveResult},
    reader::NsReader,
};
use serde_json::json;
use std::{collections::HashSet, io::Read, path::Path};

const CORE: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";

#[derive(Default)]
struct Mesh {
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
                point[i] = attr
                    .value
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

    fn triangle(&mut self, e: &BytesStart<'_>) -> Result<()> {
        let mut color = 4;
        let mut index_count = 0;
        for attr in e.attributes() {
            let attr = attr.map_err(|_| "invalid triangle attributes")?;
            match attr.key.as_ref() {
                "paint_color" => {
                    color = match attr.value.as_ref() {
                        "4" => 0,
                        "8" => 1,
                        "0C" => 2,
                        "1C" => 3,
                        _ => 5,
                    }
                }
                "v1" | "v2" | "v3" => {
                    let index = attr
                        .value
                        .parse::<usize>()
                        .map_err(|_| "invalid triangle vertex index")?;
                    self.max_vertex_index = self.max_vertex_index.max(Some(index));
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
        Ok(())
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

fn model(xml: &str, member: &str, crc: u32, output: &mut String, first: &mut bool) -> Result<()> {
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
                        if let Some(attr) = e
                            .try_get_attribute("unit")
                            .map_err(|_| "invalid model attributes")?
                        {
                            unit = match attr.value.as_ref() {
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
                        object = e
                            .try_get_attribute("id")
                            .map_err(|_| "invalid object attributes")?
                            .ok_or("missing object id")?
                            .value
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
                        stats = self::Mesh::default();
                        Mesh
                    }
                    (Some(Mesh), "vertices", true) => Vertices,
                    (Some(Mesh), "triangles", true) => Triangles,
                    (Some(Vertices), "vertex", true) => {
                        stats.vertex(&e)?;
                        Other
                    }
                    (Some(Triangles), "triangle", true) => {
                        stats.triangle(&e)?;
                        Other
                    }
                    _ => Other,
                };
                stack.push(node);
            }
            Event::End(_) => {
                if stack.pop().ok_or("unexpected closing tag")? == Mesh {
                    if stats.max_vertex_index.is_some_and(|i| i >= stats.vertices) {
                        return Err("triangle vertex index outside mesh".into());
                    }
                    let [four, eight, zero_c, one_c, inherit, complex] = stats.colors;
                    let row = json!({
                        "member":member, "expected_crc32":crc, "object":object, "unit":unit,
                        "vertices":stats.vertices, "triangles":stats.triangles,
                        "bbox":stats.bounds.map(|(min,max)| json!({"min":min,"max":max})),
                        "paint_color":{"4":four,"8":eight,"0C":zero_c,"1C":one_c,"inherit":inherit,"complex":complex},
                    });
                    if !*first {
                        append(output, ",")?;
                    }
                    append(output, &row.to_string())?;
                    *first = false;
                }
            }
            Event::DocType(_) => return Err("model XML contains a DTD".into()),
            Event::Eof if root_seen && stack.is_empty() => return Ok(()),
            Event::Eof => return Err("incomplete model XML".into()),
            _ => {}
        }
    }
}

pub fn meshes(input: &Path) -> Result<String> {
    let mut zip = crate::archive::open(input)?;
    let mut remaining = LIMIT;
    let mut output = String::from("{\"meshes\":[");
    let mut first = true;
    for i in 0..zip.len() {
        let file = zip.by_index(i).map_err(|_| "cannot open ZIP member")?;
        let name = std::str::from_utf8(file.name_raw())?;
        if file.is_dir() || !name.to_ascii_lowercase().ends_with(".model") {
            continue;
        }
        if name.contains(['\\', ':'])
            || name.chars().any(char::is_control)
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err("invalid model member path".into());
        }
        let name = name.to_owned();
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
        model(&xml, &name, crc, &mut output, &mut first)?;
    }
    append(&mut output, "]}")?;
    Ok(output)
}
