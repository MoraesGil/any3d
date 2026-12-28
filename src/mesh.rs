use crate::{Part, Result, append};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};

#[derive(Debug, PartialEq)]
pub struct Group {
    pub faces: bool,
    pub runs: Vec<(u32, String)>,
    pub count: u32,
}

impl Group {
    pub fn new(faces: bool) -> Self {
        Self {
            faces,
            runs: Vec::new(),
            count: 0,
        }
    }

    pub fn add(&mut self, n: u32, attrs: &str) -> Result<()> {
        if n == 0 {
            return Err("zero-length run".into());
        }
        self.count = self.count.checked_add(n).ok_or("mesh count overflow")?;
        if let Some((len, last)) = self.runs.last_mut()
            && last == attrs
        {
            *len += n;
        } else {
            self.runs.push((n, attrs.to_owned()));
        }
        Ok(())
    }

    pub fn expand(&self, out: &mut String) -> Result<()> {
        let (group, item) = if self.faces {
            ("triangles", "triangle")
        } else {
            ("vertices", "vertex")
        };
        append(out, &format!("<{group} count=\"{}\">", self.count))?;
        let mut index = 0;
        let mut sep = "";
        for (len, attrs) in &self.runs {
            if !attrs.is_empty() {
                for i in index..index + len {
                    append(out, &format!("{sep}<{item} index=\"{i}\" "))?;
                    append(out, attrs)?;
                    append(out, "/>")?;
                    sep = "\n";
                }
            }
            index += len;
        }
        append(out, &format!("</{group}>"))
    }
}

// Keep names (including prefixes), lexical values, entities and the order of every extra attribute.
fn extras(e: &BytesStart<'_>, faces: bool, buf: &mut String) -> Result<bool> {
    let keys: [&str; 3] = if faces {
        ["v1", "v2", "v3"]
    } else {
        ["x", "y", "z"]
    };
    buf.clear();
    let mut required = 0;
    for a in e.attributes() {
        let a = a?;
        if keys.contains(&a.key.as_ref()) {
            required += 1;
            continue;
        }
        if a.key.as_ref() == "index" {
            return Ok(false);
        }
        if !buf.is_empty() {
            buf.push(' ');
        }
        buf.push_str(a.key.as_ref());
        buf.push_str("=\"");
        let value = a.value.as_ref();
        if value.contains(['\r', '\n']) {
            return Ok(false);
        }
        if value.contains('"') {
            buf.push_str(&value.replace('"', "&quot;"));
        } else {
            buf.push_str(value);
        }
        buf.push('"');
    }
    Ok(required == 3)
}

// Unsupported markup stays verbatim instead of dropping a child, comment or extension.
fn group(reader: &mut Reader<&[u8]>, faces: bool) -> Result<Option<Group>> {
    let mut g = Group::new(faces);
    let item: &str = if faces { "triangle" } else { "vertex" };
    let mut buf = String::new();
    let mut depth = 0usize;
    let mut supported = true;
    loop {
        match reader.read_event()? {
            Event::Empty(e) if supported && e.name().as_ref() == item => {
                if extras(&e, faces, &mut buf)? {
                    g.add(1, &buf)?;
                } else {
                    supported = false;
                }
            }
            Event::Text(t) if t.as_ref().bytes().all(|c| c.is_ascii_whitespace()) => {}
            Event::Start(_) => {
                depth += 1;
                supported = false;
            }
            Event::End(_) if depth == 0 => return Ok(supported.then_some(g)),
            Event::End(_) => depth -= 1,
            Event::Eof => return Err("unterminated mesh group".into()),
            _ => supported = false,
        }
    }
}

pub fn project(text: &str) -> Result<Vec<Part>> {
    let body = text.trim_start_matches('\u{feff}');
    let offset = text.len() - body.len();
    let mut reader = Reader::from_str(body);
    let mut stack = Vec::new();
    let mut parts = Vec::new();
    let mut from = 0;
    loop {
        let start = offset + reader.buffer_position() as usize;
        match reader.read_event()? {
            Event::Start(e)
                if stack.last() == Some(&true)
                    && matches!(e.as_ref(), "triangles" | "vertices") =>
            {
                if let Some(g) = group(&mut reader, e.name().as_ref() == "triangles")? {
                    if from < start {
                        parts.push(Part::Text(text[from..start].to_owned()));
                    }
                    parts.push(Part::Group(g));
                    from = offset + reader.buffer_position() as usize;
                }
            }
            Event::Start(e) => stack.push(e.name().as_ref() == "mesh"),
            Event::End(_) => {
                stack.pop().ok_or("unexpected closing tag")?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err("incomplete XML".into());
    }
    if from < text.len() || parts.is_empty() {
        parts.push(Part::Text(text[from..].to_owned()));
    }
    Ok(parts)
}
