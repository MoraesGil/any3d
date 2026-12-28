use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MODEL: &str = "3D/3dmodel.model";
const OTHER_MODEL: &str = "3D/Objects/second.model";
const CONTENT_TYPES: &str = "[Content_Types].xml";
const THUMBNAIL: &str = "Metadata/thumbnail.png";
const INPUT: &str = "input.3mf";
const PLAN: &str = "mask.json";
const OUTPUT: &str = "output.3mf";

const CONTENT_TYPES_XML: &[u8] = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/><Default Extension="png" ContentType="image/png"/></Types>"#;
const THUMBNAIL_DATA: &[u8] = b"\x89PNG\r\n\x1a\n\x00\xff";
const MODEL_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:q="urn:fixture" unit="millimeter">
  <resources>
    <object id="1" type="model"><mesh>
      <vertices>
        <vertex x="0" y="0" z="0"/>
        <vertex x="2" y="0" z="0"/>
        <vertex x="0" y="2" z="0"/>
        <vertex x="10" y="0" z="0"/>
        <vertex x="12" y="0" z="0"/>
        <vertex x="10" y="2" z="0"/>
      </vertices>
      <triangles>
        <!-- Preserve this comment, whitespace and attribute order. -->
        <triangle v1="0" v2="1" v3="2" q:note=' paint_color="4"' paint_supports="1" paint_color="4" q:flag="a&amp;b"/>
        <triangle v1="1" v2="2" v3="0" paint_color="8843" paint_supports="3"/>
        <triangle v1="2" v2="0" v3="1" paint_supports="2"/>
        <triangle v1="3" v2="4" v3="5" paint_color="4" paint_supports="1"/>
        <triangle v1="4" v2="5" v3="3" paint_supports="2"/>
      </triangles>
    </mesh></object>
    <object id="2" type="model"><mesh>
      <vertices>
        <vertex x="0" y="0" z="0"/>
        <vertex x="2" y="0" z="0"/>
        <vertex x="0" y="2" z="0"/>
      </vertices>
      <triangles><triangle v1="0" v2="1" v3="2" paint_color="4"/></triangles>
    </mesh></object>
  </resources>
  <build><item objectid="1"/><item objectid="2"/></build>
</model>
"#;

static CASE: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new(extra_entries: &[(&str, &[u8])]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "any3d-paint-{}-{}",
            std::process::id(),
            CASE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let fixture = Self(dir);
        let mut writer = ZipWriter::new(File::create(fixture.0.join(INPUT)).unwrap());
        let entries = [
            (CONTENT_TYPES, CONTENT_TYPES_XML),
            (MODEL, MODEL_XML.as_bytes()),
            (OTHER_MODEL, MODEL_XML.as_bytes()),
            (THUMBNAIL, THUMBNAIL_DATA),
        ];
        for &(name, contents) in entries.iter().chain(extra_entries) {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap();
        fixture
    }

    fn archive(&self, name: &str) -> ZipArchive<File> {
        ZipArchive::new(File::open(self.0.join(name)).unwrap()).unwrap()
    }

    fn brush(&self, from: &str, to: &str) -> Value {
        let crc = self.archive(INPUT).by_name(MODEL).unwrap().crc32();
        json!({
            "member": MODEL,
            "object": 1,
            "expected_crc32": crc,
            "from": from,
            "to": to,
            "axes": "xy",
            "polygons": [[[-1, -1], [3, -1], [3, 3], [-1, 3]]],
        })
    }

    fn write_plan(&self, plan: &Value) {
        fs::write(self.0.join(PLAN), plan.to_string()).unwrap();
    }

    fn paint(&self, destination: &str, expected_success: bool) {
        let result = Command::new(env!("CARGO_BIN_EXE_any3d"))
            .args(["paint", INPUT, PLAN, destination])
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            expected_success,
            "paint exit status {}\n{}",
            result.status,
            String::from_utf8_lossy(&result.stderr),
        );
    }

    fn assert_rejected(&self) {
        let original = fs::read(self.0.join(INPUT)).unwrap();
        self.paint(OUTPUT, false);
        assert!(!self.0.join(OUTPUT).exists());
        assert_eq!(fs::read(self.0.join(INPUT)).unwrap(), original);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn member(archive: &mut ZipArchive<File>, name: &str) -> Vec<u8> {
    let mut contents = Vec::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_end(&mut contents)
        .unwrap();
    contents
}

#[test]
fn changes_only_the_matching_face_of_the_selected_object_and_model() {
    let fixture = Fixture::new(&[]);
    let original = fs::read(fixture.0.join(INPUT)).unwrap();
    fixture.write_plan(&json!([fixture.brush("4", "8")]));
    fixture.paint(OUTPUT, true);

    let mut result = fixture.archive(OUTPUT);
    let expected = MODEL_XML.replacen(
        r#"paint_supports="1" paint_color="4" q:flag="a&amp;b""#,
        r#"paint_supports="1" paint_color="8" q:flag="a&amp;b""#,
        1,
    );
    assert_eq!(member(&mut result, MODEL), expected.as_bytes());
    assert_eq!(member(&mut result, OTHER_MODEL), MODEL_XML.as_bytes());
    assert_eq!(member(&mut result, CONTENT_TYPES), CONTENT_TYPES_XML);
    assert_eq!(member(&mut result, THUMBNAIL), THUMBNAIL_DATA);
    assert_eq!(result.len(), 4);
    assert_eq!(fs::read(fixture.0.join(INPUT)).unwrap(), original);
}

#[test]
fn adds_paint_only_to_the_selected_inherited_face() {
    let fixture = Fixture::new(&[]);
    fixture.write_plan(&json!([fixture.brush("inherit", "0C")]));
    fixture.paint(OUTPUT, true);

    let expected = MODEL_XML.replacen(
        r#"<triangle v1="2" v2="0" v3="1" paint_supports="2"/>"#,
        r#"<triangle v1="2" v2="0" v3="1" paint_supports="2" paint_color="0C"/>"#,
        1,
    );
    assert_eq!(
        member(&mut fixture.archive(OUTPUT), MODEL),
        expected.as_bytes()
    );
}

#[test]
fn rejects_a_stale_expected_crc() {
    let fixture = Fixture::new(&[]);
    let mut brush = fixture.brush("4", "8");
    brush["expected_crc32"] = json!(brush["expected_crc32"].as_u64().unwrap() ^ 1);
    fixture.write_plan(&json!([brush]));
    fixture.assert_rejected();
}

#[test]
fn rejects_a_missing_mask_file() {
    Fixture::new(&[]).assert_rejected();
}

#[test]
fn rejects_invalid_masks() {
    let fixture = Fixture::new(&[]);
    fixture.write_plan(&json!([]));
    fixture.assert_rejected();

    let mut brush = fixture.brush("4", "8");
    brush["polygons"] = json!([]);
    fixture.write_plan(&json!([brush]));
    fixture.assert_rejected();

    brush["polygons"] = json!([[[0, 0], [2, 2]]]);
    fixture.write_plan(&json!([brush]));
    fixture.assert_rejected();
}

#[test]
fn rejects_a_mask_that_selects_no_matching_triangles() {
    let fixture = Fixture::new(&[]);
    let mut brush = fixture.brush("4", "8");
    brush["polygons"] = json!([[[20, 20], [22, 20], [22, 22], [20, 22]]]);
    fixture.write_plan(&json!([brush]));
    fixture.assert_rejected();
}

#[test]
fn rejects_a_project_containing_gcode() {
    let fixture = Fixture::new(&[("Metadata/plate_1.gcode", b"G28\n")]);
    fixture.write_plan(&json!([fixture.brush("4", "8")]));
    fixture.assert_rejected();
}

#[test]
fn never_overwrites_the_input_or_an_existing_output() {
    let fixture = Fixture::new(&[]);
    let original = fs::read(fixture.0.join(INPUT)).unwrap();
    fixture.write_plan(&json!([fixture.brush("4", "8")]));
    fs::write(fixture.0.join(OUTPUT), b"existing output").unwrap();

    fixture.paint(OUTPUT, false);
    fixture.paint(INPUT, false);
    assert_eq!(
        fs::read(fixture.0.join(OUTPUT)).unwrap(),
        b"existing output"
    );
    assert_eq!(fs::read(fixture.0.join(INPUT)).unwrap(), original);
}
