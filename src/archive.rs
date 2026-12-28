use crate::{LIMIT, Member, Part, Result, mesh};
use std::{
    cell::Cell,
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    rc::Rc,
};
use zip::ZipArchive;

// The ZIP library reads its index before callers can check the entry count.
// Bound that phase independently from member reads, including repeated seeks.
pub struct Input {
    file: File,
    directory_budget: Rc<Cell<Option<usize>>>,
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(left) = self.directory_budget.get() else {
            return self.file.read(buf);
        };
        if left == 0 && !buf.is_empty() {
            return Err(io::Error::other("ZIP directory read limit exceeded"));
        }
        let len = left.min(buf.len());
        let n = self.file.read(&mut buf[..len])?;
        self.directory_budget.set(Some(left - n));
        Ok(n)
    }
}

impl Seek for Input {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

pub fn open(path: &Path) -> Result<ZipArchive<Input>> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > LIMIT as u64 {
        return Err("expected a regular ZIP file up to 512 MiB".into());
    }
    let budget = Rc::new(Cell::new(Some(8 * 1024 * 1024)));
    let zip = ZipArchive::new(Input {
        file,
        directory_budget: budget.clone(),
    })
    .map_err(|_| "invalid ZIP or excessive directory size")?;
    budget.set(None);
    if zip.has_duplicate_names() {
        return Err("duplicate ZIP member name".into());
    }
    if zip.len() > 16_384 {
        return Err("too many ZIP entries".into());
    }
    Ok(zip)
}

fn entries(zip: &ZipArchive<Input>) -> Result<Vec<(usize, String)>> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for i in 0..zip.len() {
        let file = zip.by_index_data(i)?;
        let name = file.name()?.into_owned();
        if name.is_empty() || name.chars().any(char::is_control) || !seen.insert(name.clone()) {
            return Err("ambiguous ZIP member name".into());
        }
        if !file.is_dir() {
            result.push((i, name));
        }
    }
    Ok(result)
}

pub fn list(path: &Path) -> Result<Vec<String>> {
    let zip = open(path)?;
    Ok(entries(&zip)?.into_iter().map(|(_, name)| name).collect())
}

pub fn read(path: &Path, selected: Option<&str>) -> Result<Vec<Member>> {
    let mut zip = open(path)?;
    let mut members = Vec::new();
    let mut remaining = LIMIT;
    let mut images = 0;
    for (index, name) in entries(&zip)? {
        if selected.is_some_and(|n| !crate::matches_member(&name, n)) {
            continue;
        }
        let file = zip.by_index(index)?;
        let size = file.size();
        if size > remaining as u64 {
            return Err("ZIP expansion exceeds 512 MiB".into());
        }
        let mut bytes = Vec::new();
        file.take(size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err("wrong ZIP member length".into());
        }
        remaining -= bytes.len();
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(b"\xff\xd8\xff") {
            images += 1;
            continue;
        }
        let text =
            String::from_utf8(bytes).map_err(|_| "unrecognized binary or non-UTF-8 member")?;
        if text.contains('\0') {
            return Err("NUL in text member".into());
        }
        let parts = if name.to_ascii_lowercase().ends_with(".model") {
            mesh::project(&text)?
        } else {
            vec![Part::Text(text)]
        };
        members.push(Member { name, parts });
    }
    if images > 0 {
        eprintln!("{images} PNG/JPEG images excluded");
    }
    if members.is_empty() {
        return Err("no matching text member".into());
    }
    Ok(members)
}
