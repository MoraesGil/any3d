use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(members: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "any3d-catalog-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let mut zip = ZipWriter::new(File::create(dir.join("in.3mf")).unwrap());
        for &(name, xml) in members {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        Self(dir)
    }

    fn input(&self) -> PathBuf {
        self.0.join("in.3mf")
    }
    fn run(&self) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_any3d"))
            .current_dir(&self.0)
            .args(["meshes", "in.3mf", "out.json"])
            .output()
            .unwrap()
    }
    fn output(&self) -> PathBuf {
        self.0.join("out.json")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn crc(path: &Path, index: usize) -> u32 {
    ZipArchive::new(File::open(path).unwrap())
        .unwrap()
        .by_index(index)
        .unwrap()
        .crc32()
}

#[test]
fn reports_each_local_mesh_and_only_known_color_categories() {
    let xml = r#"<model unit="inch" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:ext="urn:extension">
      <resources><object id="3" name="PRIVATE-LABEL"><mesh><vertices>
        <vertex x="-1" y="4" z="0"/><vertex x="2" y="-5" z="0"/><vertex x="0" y="0" z="1"/>
        <ext:vertex x="100" y="100" z="100"/>
        <vertex xmlns="" x="101" y="101" z="101"/>
      </vertices><triangles>
        <triangle v1="0" v2="1" v3="2" paint_color="4"/><triangle v1="0" v2="1" v3="2" paint_color="8"/>
        <triangle v1="0" v2="1" v3="2" paint_color="0C"/><triangle v1="0" v2="1" v3="2" paint_color="1C"/>
        <triangle v1="0" v2="1" v3="2" paint_color="PRIVATE-PAINT"/><triangle v1="0" v2="1" v3="2"></triangle>
        <triangle v1="0" v2="1" v3="2" paint_color=""/>
      </triangles></mesh></object>
      <object id="5"><components><component objectid="3" transform="1 0 0 0 1 0 0 0 1 8 8 8"/></components></object>
      </resources></model>"#;
    let other = "<model><resources><object id='3'><mesh/></object></resources></model>";
    let fixture = Fixture::new(&[("3D/3dmodel.model", xml), ("3D/Objects/part.model", other)]);
    assert!(fixture.run().status.success());
    let raw = fs::read_to_string(fixture.output()).unwrap();
    assert!(!raw.contains("PRIVATE"));
    let result: Value = serde_json::from_str(&raw).unwrap();
    let rows = result["meshes"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        json!({
            "member":"3D/3dmodel.model", "object":3, "expected_crc32":crc(&fixture.input(),0),
            "unit":"inch", "vertices":3, "triangles":7,
            "bbox":{"min":[-1.0,-5.0,0.0],"max":[2.0,4.0,1.0]},
            "paint_color":{"4":1,"8":1,"0C":1,"1C":1,"inherit":1,"complex":2}
        })
    );
    assert_eq!(rows[1]["unit"], "millimeter");
    assert!(rows[1]["bbox"].is_null());
    assert_eq!(rows[1]["expected_crc32"], crc(&fixture.input(), 1));
}

#[test]
fn refuses_ambiguous_members_and_invalid_geometry_without_partial_output() {
    for (member, xml) in [
        (
            "3D/test.model",
            "<model><resources><object id='1'/><object id='1'/></resources></model>",
        ),
        (
            "3D/test.model",
            "<model><resources><object id='2'><mesh><vertices><vertex x='NaN' y='1' z='0'/></vertices></mesh></object></resources></model>",
        ),
        ("../outside.model", "<model/>"),
        ("3D/test.model", "<model><resources>"),
    ] {
        let fixture = Fixture::new(&[(member, xml)]);
        assert!(!fixture.run().status.success());
        assert!(!fixture.output().exists());
    }
    let fixture = Fixture::new(&[("x.model", "<model/>"), ("y.model", "<model/>")]);
    let mut bytes = fs::read(fixture.input()).unwrap();
    for i in 0..bytes.len() - 6 {
        if bytes[i..].starts_with(b"y.model") {
            bytes[i] = b'x';
        }
    }
    fs::write(fixture.input(), bytes).unwrap();
    assert!(!fixture.run().status.success());
    assert!(!fixture.output().exists());
}

#[test]
fn checks_all_three_indices_against_the_current_mesh() {
    let vertices = "<vertices><vertex x='0' y='0' z='0'/><vertex x='1' y='0' z='0'/><vertex x='0' y='1' z='0'/></vertices>";
    for (attrs, reason) in [
        ("v2='0' v3='1'", "missing triangle vertex index"),
        ("v1='0' v3='1'", "missing triangle vertex index"),
        ("v1='0' v2='1'", "missing triangle vertex index"),
        (
            "v1='0' v2='0' v3='PRIVATE-INDEX'",
            "invalid triangle vertex index",
        ),
        ("v1='-1' v2='1' v3='0'", "invalid triangle vertex index"),
        ("v1='3' v2='1' v3='0'", "triangle vertex index outside mesh"),
        ("v1='0' v2='3' v3='0'", "triangle vertex index outside mesh"),
        ("v1='0' v2='1' v3='3'", "triangle vertex index outside mesh"),
        ("v1='0' v1='1' v3='0'", "invalid triangle attributes"),
    ] {
        let xml = format!(
            "<model><resources><object id='1'><mesh>{vertices}<triangles><triangle {attrs}/></triangles></mesh></object></resources></model>"
        );
        let fixture = Fixture::new(&[("3D/PRIVATE.model", &xml)]);
        let result = fixture.run();
        assert!(!result.status.success());
        assert_eq!(
            String::from_utf8(result.stderr).unwrap().trim(),
            format!("any3d: {reason}")
        );
        assert!(!fixture.output().exists());
    }
}
