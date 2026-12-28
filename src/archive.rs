use crate::{LIMIT, Member, Part, Result, mesh};
use std::{collections::HashSet, fs::File, io::Read, path::Path};
use zip::ZipArchive;

fn names(zip: &mut ZipArchive<File>) -> Result<Vec<String>> {
    if zip.len() > 16_384 {
        return Err("too many ZIP entries".into());
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        let name = std::str::from_utf8(file.name_raw())?;
        if name.is_empty() || name.chars().any(char::is_control) || !seen.insert(name.to_owned()) {
            return Err("ambiguous ZIP member name".into());
        }
        if !file.is_dir() {
            result.push(name.to_owned());
        }
    }
    Ok(result)
}

pub fn list(path: &Path) -> Result<Vec<String>> {
    names(&mut ZipArchive::new(File::open(path)?)?)
}

pub fn read(path: &Path, selected: Option<&str>) -> Result<Vec<Member>> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    let names = names(&mut zip)?;
    let mut members = Vec::new();
    let mut remaining = LIMIT;
    let mut images = 0;
    for name in names {
        if selected.is_some_and(|n| !crate::matches_member(&name, n)) {
            continue;
        }
        let file = zip.by_name(&name)?;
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
