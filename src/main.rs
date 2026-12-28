use std::env;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

mod archive;
mod catalog;
mod codec;
mod geometry;
mod mesh;
mod paint;
mod publish;
mod settings;
mod stl;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const LIMIT: usize = 512 * 1024 * 1024;

#[derive(Debug, PartialEq)]
struct Member {
    name: String,
    parts: Vec<Part>,
}
#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    Group(mesh::Group),
}

fn join(members: &[Member]) -> Result<String> {
    let mut out = String::new();
    for (i, member) in members.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for part in &member.parts {
            match part {
                Part::Text(s) => append(&mut out, s)?,
                Part::Group(g) => g.expand(&mut out)?,
            }
        }
    }
    Ok(out)
}

fn append(out: &mut String, text: &str) -> Result<()> {
    if text.len() > LIMIT.saturating_sub(out.len()) {
        return Err("output limit exceeded".into());
    }
    out.push_str(text);
    Ok(())
}

fn read_pack(path: &Path) -> Result<Vec<Member>> {
    let mut s = String::new();
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_string(&mut s)?;
    if s.len() > LIMIT {
        return Err("input limit exceeded".into());
    }
    codec::decode(&s)
}

fn save(path: &Path, s: &str) -> Result<()> {
    publish::write(path, |file| {
        file.write_all(s.as_bytes())?;
        Ok(())
    })
}

fn matches_member(name: &str, selector: &str) -> bool {
    match selector {
        "--configs" => name.to_ascii_lowercase().ends_with(".config"),
        _ => name == selector,
    }
}

// Project settings as saved, without interpreting inheritance or printer defaults.
fn get(input: &Path, keys: &[String]) -> Result<String> {
    const PROJECT: &str = "Metadata/project_settings.config";
    let members = if input.extension().is_some_and(|ext| ext == "props") {
        read_pack(input)?
    } else {
        archive::read(input, Some(PROJECT))?
    };
    let member = members
        .iter()
        .find(|m| m.name == PROJECT)
        .ok_or("missing project settings")?;
    let [Part::Text(text)] = member.parts.as_slice() else {
        return Err("invalid project settings".into());
    };
    let obj: serde_json::Map<String, serde_json::Value> = settings::parse(text)?;
    let mut result = serde_json::Map::new();
    for k in keys {
        result.insert(
            k.clone(),
            obj.get(k).ok_or("unknown project setting")?.clone(),
        );
    }
    Ok(serde_json::to_string(&result)?)
}

const HELP: &str = "any3d meshes INPUT.3mf OUTPUT.json
any3d geometry INPUT.3mf OUTPUT.json [--member PATH] [--object ID] [--expected-crc32 N]
any3d verify-geometry A.3mf B.3mf [--member PATH] [--object ID]
any3d paint INPUT.3mf MASK.json OUTPUT.3mf
any3d inspect INPUT.stl OUTPUT.json
any3d create INPUT.stl OUTPUT.3mf
any3d pack|raw INPUT.3mf OUTPUT [MEMBER|--configs]
any3d expand INPUT.props OUTPUT [MEMBER|--configs]
any3d verify INPUT.3mf INPUT.props [MEMBER|--configs]
any3d get INPUT.3mf|INPUT.props OUTPUT KEY...
any3d list INPUT.3mf

raw, pack, expand and verify cover properties. Use geometry for vertices and triangle indices.
geometry and verify-geometry use local coordinates. Check assembly transforms separately.
verify-geometry ignores paint and other attributes. Use meshes or pack to inspect those.";

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os()
        .skip(1)
        .map(|s| s.into_string().map_err(|_| "arguments must be UTF-8"))
        .collect::<std::result::Result<_, _>>()?;
    if matches!(args.as_slice(),[x] if x=="--help" || x=="-h") {
        println!("{HELP}");
        return Ok(());
    }
    if matches!(args.as_slice(),[x] if x=="--version" || x=="-V") {
        println!("any3d {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    match args.as_slice() {
        [cmd, input, output, flags @ ..] if cmd == "geometry" => {
            geometry::save(Path::new(input), Path::new(output), flags)?
        }
        [cmd, a, b, flags @ ..] if cmd == "verify-geometry" => {
            geometry::verify(Path::new(a), Path::new(b), flags)?
        }
        [cmd, input, output] if cmd == "meshes" => {
            save(Path::new(output), &catalog::meshes(Path::new(input))?)?
        }
        [cmd, input, plan, output] if cmd == "paint" => {
            paint::paint(Path::new(input), Path::new(plan), Path::new(output))?
        }
        [cmd, input, output] if cmd == "inspect" => {
            save(Path::new(output), &stl::inspect(Path::new(input))?)?
        }
        [cmd, input, output] if cmd == "create" => {
            stl::create(Path::new(input), Path::new(output))?
        }
        [cmd, input, output, keys @ ..] if cmd == "get" && !keys.is_empty() => {
            save(Path::new(output), &get(Path::new(input), keys)?)?;
        }
        [cmd, input] if cmd == "list" => {
            for name in archive::list(Path::new(input))? {
                println!("{name}");
            }
        }
        [cmd, input, packed, ..] if cmd == "verify" && args.len() <= 4 => {
            let orig = archive::read(Path::new(input), args.get(3).map(String::as_str))?;
            let mut other = read_pack(Path::new(packed))?;
            if let Some(selector) = args.get(3) {
                other.retain(|m| matches_member(&m.name, selector));
            }
            if other.is_empty() {
                return Err("member not found".into());
            }
            if orig != other {
                return Err("different properties or member order".into());
            }
            println!(
                "Property match: {} text members (geometry and images excluded)",
                orig.len()
            );
        }
        [cmd, input, output, ..] if args.len() <= 4 => {
            let selected = args.get(3).map(String::as_str);
            let source = Path::new(input);
            let s = match cmd.as_str() {
                "pack" => codec::encode(archive::read(source, selected)?)?,
                "raw" => join(&archive::read(source, selected)?)?,
                "expand" => {
                    let mut members = read_pack(source)?;
                    if let Some(name) = selected {
                        members.retain(|m| matches_member(&m.name, name));
                    }
                    if members.is_empty() {
                        return Err("member not found".into());
                    }
                    join(&members)?
                }
                _ => return Err(HELP.into()),
            };
            save(Path::new(output), &s)?;
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("any3d: {e}");
        std::process::exit(1);
    }
}
