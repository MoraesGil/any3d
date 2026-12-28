use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
use zip::{ZipWriter, write::SimpleFileOptions};

static CASE: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(entries: &[(&str, &[u8])]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "any3d-{}-{}",
            std::process::id(),
            CASE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let mut zip = ZipWriter::new(File::create(dir.join("test.3mf")).unwrap());
        for &(name, content) in entries {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap();
        Self(dir)
    }
    fn invoke(&self, args: &[&str], expected: bool) {
        let res = Command::new(env!("CARGO_BIN_EXE_any3d"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert_eq!(
            res.status.success(),
            expected,
            "{args:?} {}",
            String::from_utf8_lossy(&res.stderr)
        );
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }
    fn roundtrip(&self, expected: &str) {
        self.invoke(&["pack", "test.3mf", "test.props"], true);
        self.invoke(&["pack", "test.3mf", "second.props"], true);
        assert_eq!(self.read("test.props"), self.read("second.props"));
        self.invoke(&["verify", "test.3mf", "test.props"], true);
        self.invoke(&["expand", "test.props", "expanded"], true);
        self.invoke(&["raw", "test.3mf", "raw"], true);
        assert_eq!(self.read("expanded"), expected);
        assert_eq!(self.read("raw"), expected);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const PROJECT: &str = "Metadata/project_settings.config";
#[test]
fn archive_size_checked_before_parsing() {
    let f = Fixture::new(&[("a", b"test")]);
    let path = f.0.join("test.3mf");
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(512 * 1024 * 1024 + 1)
        .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_any3d"))
        .arg("list")
        .arg(path)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("512 MiB"));
}

#[test]
fn vertex_and_face_attributes_keep_indices_and_empty_values() {
    let xml = r#"<mesh xmlns:q="urn:q"><vertices><vertex x="1" y="3" z="8" q:flag=""/></vertices><triangles><triangle v1="0" v2="1" v3="2"/><triangle v3="0" v2="1" v1="2" paint_color="00" paint_supports="1" q:new="a&amp;b"/><triangle v1="0" v2="2" v3="1" paint_color="00" paint_supports="1" q:new="a&amp;b"/></triangles></mesh>"#;
    let f = Fixture::new(&[
        ("3D/模型.model", xml.as_bytes()),
        ("thumb.png", b"\x89PNG\r\n\x1a\n"),
    ]);
    f.roundtrip(r#"<mesh xmlns:q="urn:q"><vertices count="1"><vertex index="0" q:flag=""/></vertices><triangles count="3"><triangle index="1" paint_color="00" paint_supports="1" q:new="a&amp;b"/>
<triangle index="2" paint_color="00" paint_supports="1" q:new="a&amp;b"/></triangles></mesh>"#);
    assert!(f.read("test.props").contains("@T 3 -1"));
}
#[test]
fn preserves_unsupported_xml_and_fails_closed_on_truncation() {
    let original = "<mesh><triangles><!-- note --><extra/></triangles><vertices x='1'/></mesh>";
    Fixture::new(&[("extra.model", original.as_bytes())]).roundtrip(original);
    Fixture::new(&[("bad.model", b"<mesh><triangles>")])
        .invoke(&["pack", "test.3mf", "bad.props"], false);
}
#[test]
fn project_arrays_and_selectors() {
    let src = "{\n    \"z\": [\n        \"a=ñ\",\n        \"a=ñ\"\n    ],\n    \"a\": \"2*\\\"q\\\"\"\n}\n";
    let f = Fixture::new(&[
        (PROJECT, src.as_bytes()),
        ("empty.config", b""),
        ("misc.xml", b"<r/>"),
    ]);
    f.roundtrip(&format!("{src}\n\n<r/>"));
    assert!(f.read("test.props").contains("z=2*\"a=ñ\""));
    f.invoke(&["expand", "test.props", "configs", "--configs"], true);
    assert_eq!(f.read("configs"), format!("{src}\n"));
    f.invoke(&["get", "test.props", "data.json", "z"], true);
    assert_eq!(f.read("data.json"), r#"{"z":["a=ñ","a=ñ"]}"#);
    f.invoke(&["get", "test.3mf", "missing", "unknown"], false);
    f.invoke(&["pack", "test.3mf", "part.props", PROJECT], true);
    f.invoke(&["verify", "test.3mf", "part.props", PROJECT], true);
    f.invoke(&["verify", "test.3mf", "part.props"], false);
}
#[test]
fn preserves_literal_directives_duplicate_keys_crlf_and_trailing_fragments() {
    let src = "@F same name\r\n@END\n@L 1 stuff\n@+foo\n@= 14\n@\nlong line repeated\nlong line repeated\n@fragment";
    let settings = "{\n    \"a\": \"q\",\n    \"a\": \"z\"\n}\n";
    let f = Fixture::new(&[("misc.txt", src.as_bytes()), (PROJECT, settings.as_bytes())]);
    f.roundtrip(&format!("{src}\n{settings}"));
    assert!(!f.read("test.props").contains("@J Metadata/"));
}
#[test]
fn rejects_broken_runs_or_corruption_and_does_not_overwrite() {
    let f = Fixture::new(&[(
        "a.model",
        br#"<mesh><triangles><triangle v1="0" v2="1" v3="2" paint_color="x"/></triangles></mesh>"#,
    )]);
    f.invoke(&["pack", "test.3mf", "test.props"], true);
    let packed = f.read("test.props");
    assert!(packed.contains("@T 1 a1"));
    for bad in ["@T 1 a0", "@T 1 z1", "@T 2 a1", "@T 1 a4294967296"] {
        fs::write(f.0.join("bad.props"), packed.replace("@T 1 a1", bad)).unwrap();
        f.invoke(&["expand", "bad.props", "bad.txt"], false);
        assert!(!f.0.join("bad.txt").exists());
    }
    fs::write(
        f.0.join("wrong.props"),
        packed.replace("paint_color=\"x\"", "paint_color=\"y\""),
    )
    .unwrap();
    f.invoke(&["verify", "test.3mf", "wrong.props"], false);
    f.invoke(&["raw", "test.3mf", "test.props"], false);
    assert_eq!(f.read("test.props"), packed);
}
#[test]
fn unrecognized_binary_is_not_silently_dropped() {
    let f = Fixture::new(&[(PROJECT, b"{}"), ("extra.bin", b"\0\xff")]);
    f.invoke(&["pack", "test.3mf", "test.props"], false);
    assert!(!f.0.join("test.props").exists());
    f.invoke(&["pack", "test.3mf", "only.props", "--configs"], true);
}
