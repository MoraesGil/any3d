use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "3D/3dmodel.model";
const PART: &str = "3D/Objects/part.model";
const MODEL: &str = r#"<model unit="inch" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:q="urn:q">
  <resources>
    <object id="7"><mesh>
      <vertices>
        <vertex x="-1.5" y="0" z="0"/>
        <vertex y="0" z="0" x="3" q:flag="A&amp;B"/>
        <vertex x="0" y="2" z="0"/>
        <vertex x="0.25" y="1" z="1"/>
      </vertices>
      <triangles>
        <triangle v1="2" v2="0" v3="3"/>
        <triangle v3="2" v1="3" v2="1" paint_color="0C" paint_supports="" q:note="&#x41;&quot;"/>
      </triangles>
    </mesh></object>
    <object id="8"><components><component objectid="7" transform="1 0 0 0 1 0 0 0 1 10 20 30"/></components></object>
  </resources>
  <build><item objectid="8" transform="1 0 0 0 1 0 0 0 1 5 6 7"/></build>
</model>"#;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new(entries: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "any3d-geometry-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let fixture = Self(dir);
        fixture.archive("in.3mf", entries);
        fixture
    }

    fn archive(&self, path: &str, entries: &[(&str, &str)]) {
        let mut zip = ZipWriter::new(File::create(self.0.join(path)).unwrap());
        for &(name, xml) in entries {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    fn crc(&self, member: &str) -> u32 {
        ZipArchive::new(File::open(self.0.join("in.3mf")).unwrap())
            .unwrap()
            .by_name(member)
            .unwrap()
            .crc32()
    }

    fn invoke(&self, args: &[&str], success: bool) {
        let output = Command::new(env!("CARGO_BIN_EXE_any3d"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.code().is_some_and(|code| code != 101));
    }

    fn verify_geometry(&self, flags: &[&str], success: bool) {
        let args = [&["verify-geometry", "in.3mf", "other.3mf"][..], flags].concat();
        self.invoke(&args, success);
    }

    fn export(&self, flags: &[&str]) -> Value {
        let args = [&["geometry", "in.3mf", "out.json"][..], flags].concat();
        self.invoke(&args, true);
        serde_json::from_slice(&fs::read(self.0.join("out.json")).unwrap()).unwrap()
    }

    fn reject(&self, flags: &[&str]) {
        let args = [&["geometry", "in.3mf", "out.json"][..], flags].concat();
        self.invoke(&args, false);
        assert!(!self.0.join("out.json").exists(), "{flags:?}");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn exports_local_coordinates_order_winding_and_sparse_decoded_attributes() {
    let other = MODEL.replace(" unit=\"inch\"", "");
    let fixture = Fixture::new(&[(MAIN, MODEL), (PART, &other)]);
    let output = fixture.export(&[]);
    assert_eq!(output["space"], "local");
    let meshes = output["meshes"].as_array().unwrap();
    assert_eq!(meshes.len(), 2);
    for (mesh, member, unit) in [(&meshes[0], MAIN, "inch"), (&meshes[1], PART, "millimeter")] {
        assert_eq!(mesh["member"], member);
        assert_eq!(mesh["object"], 7);
        assert_eq!(mesh["expected_crc32"], fixture.crc(member));
        assert_eq!(mesh["unit"], unit);
        assert_eq!(
            mesh["vertices"],
            json!([
                [-1.5, 0.0, 0.0],
                [3.0, 0.0, 0.0],
                [0.0, 2.0, 0.0],
                [0.25, 1.0, 1.0]
            ])
        );
        assert_eq!(mesh["triangles"], json!([[2, 0, 3], [3, 1, 2]]));
        assert_eq!(mesh["vertex_attributes"], json!({"1":{"q:flag":"A&B"}}));
        assert_eq!(
            mesh["triangle_attributes"],
            json!({"1":{"paint_color":"0C","paint_supports":"","q:note":"A\""}})
        );
    }
}

#[test]
fn selects_member_and_object_and_checks_the_selected_members_crc() {
    let other = MODEL.replace("inch", "meter").replace(
        "</resources>",
        r#"<object id="3"><mesh><vertices>
            <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/>
            </vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles>
          </mesh></object></resources>"#,
    );
    let fixture = Fixture::new(&[(MAIN, MODEL), (PART, &other)]);
    fixture.reject(&["--object", "7"]);
    fixture.reject(&["--member", PART, "--object", "8"]);
    fixture.reject(&["--member", "missing.model"]);
    fixture.reject(&[
        "--member",
        PART,
        "--object",
        "7",
        "--expected-crc32",
        &fixture.crc(MAIN).to_string(),
    ]);
    let output = fixture.export(&[
        "--member",
        PART,
        "--object",
        "7",
        "--expected-crc32",
        &fixture.crc(PART).to_string(),
    ]);
    assert_eq!(output["meshes"].as_array().unwrap().len(), 1);
    assert_eq!(output["meshes"][0]["member"], PART);
    assert_eq!(output["meshes"][0]["object"], 7);
    assert_eq!(output["meshes"][0]["unit"], "meter");
}

#[test]
fn filters_by_object_alone_or_member_alone() {
    let other = MODEL.replace("id=\"7\"", "id=\"2\"");
    for flags in [["--object", "2"], ["--member", PART]] {
        let fixture = Fixture::new(&[(MAIN, MODEL), (PART, &other)]);
        let output = fixture.export(&flags);
        assert_eq!(output["meshes"].as_array().unwrap().len(), 1);
        assert_eq!(output["meshes"][0]["object"], 2);
        assert_eq!(output["meshes"][0]["member"], PART);
    }
}

#[test]
fn rejects_bad_arguments_and_never_replaces_existing_output() {
    let fixture = Fixture::new(&[(MAIN, MODEL)]);
    for flags in [
        &["--unknown"][..],
        &["--object"],
        &["--object", "bad"],
        &["--object", "99"],
        &["--member"],
        &["--expected-crc32", "4294967296"],
        &["--object", "7", "--object", "7"],
    ] {
        fixture.reject(flags);
    }
    let path = fixture.0.join("out.json");
    fs::write(&path, b"keep").unwrap();
    fixture.invoke(&["geometry", "in.3mf", "out.json"], false);
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
fn rejects_invalid_second_mesh_without_publishing_the_first() {
    for bad in [
        MODEL.replace("v1=\"2\"", "v1=\"4\""),
        MODEL.replace("v2=\"0\"", "v2=\"-1\""),
        MODEL.replace("v3=\"2\"", ""),
        MODEL.replace("x=\"3\"", "x=\"NaN\""),
        MODEL.replace("id=\"8\"", "id=\"7\""),
        MODEL.replace("paint_color=\"0C\"", "paint_color=\"4\" paint_color=\"8\""),
        format!("<!DOCTYPE model>{MODEL}"),
    ] {
        let fixture = Fixture::new(&[(MAIN, MODEL), (PART, &bad)]);
        fixture.reject(&[]);
        fixture.invoke(&["verify-geometry", "in.3mf", "in.3mf"], false);
    }
}

#[test]
fn rejects_duplicate_zip_member_names() {
    let fixture = Fixture::new(&[("x.model", MODEL), ("y.model", MODEL)]);
    let input = fixture.0.join("in.3mf");
    let mut bytes = fs::read(&input).unwrap();
    // ZipWriter rejects duplicate names. Rename the local and central directory entries.
    let offsets: Vec<_> = bytes
        .windows(7)
        .enumerate()
        .filter_map(|(i, name)| (name == b"y.model").then_some(i))
        .collect();
    assert_eq!(offsets.len(), 2);
    for offset in offsets {
        bytes[offset] = b'x';
    }
    fs::write(input, bytes).unwrap();
    fixture.reject(&[]);
}

#[test]
fn detects_coordinate_or_index_changes_invisible_to_properties() {
    let fixture = Fixture::new(&[(MAIN, MODEL)]);
    fixture.archive("other.3mf", &[(MAIN, MODEL)]);
    fixture.verify_geometry(&[], true);
    fixture.invoke(&["pack", "in.3mf", "in.props"], true);
    for changed in [
        MODEL.replace("x=\"0.25\"", "x=\"0.75\""),
        MODEL.replace("v2=\"0\"", "v2=\"1\""),
    ] {
        fixture.archive("other.3mf", &[(MAIN, &changed)]);
        fixture.invoke(&["verify", "other.3mf", "in.props"], true);
        fixture.verify_geometry(&[], false);
    }
}

#[test]
fn verifies_only_the_selected_mesh_and_ignores_extra_attributes() {
    let fixture = Fixture::new(&[(MAIN, MODEL), (PART, MODEL)]);
    let painted = MODEL.replace("0C", "1C").replace("A&amp;B", "changed");
    let moved = MODEL.replace("x=\"0.25\"", "x=\"0.5\"");
    fixture.archive("other.3mf", &[(MAIN, &painted), (PART, &moved)]);
    fixture.verify_geometry(&[], false);
    fixture.verify_geometry(&["--member", MAIN, "--object", "7"], true);
    fixture.verify_geometry(&["--member", PART, "--object", "7"], false);
    fixture.archive("other.3mf", &[(MAIN, &painted), (PART, MODEL)]);
    fixture.verify_geometry(&[], true);
    fixture.verify_geometry(&["--object", "7"], false);
    fixture.verify_geometry(&["--object", "99"], false);
    fixture.verify_geometry(&["--unknown"], false);
}

#[test]
fn retains_decimal_precision_and_normalizes_xml_numbers() {
    let source = MODEL
        .replace("-1.5", "-00015.000E-1")
        .replace("x=\"3\"", "x=\"+.0030e3\"")
        .replace("y=\"2\"", "y=\"&#50;.\"")
        .replace("0.25", "0.25000000000000000000000000001");
    let fixture = Fixture::new(&[(MAIN, &source)]);
    let output = fixture.export(&[]);
    assert_eq!(output["meshes"][0]["vertices"][0][0], -1.5);
    assert_eq!(output["meshes"][0]["vertices"][1][0], 3.0);
    let raw = fs::read_to_string(fixture.0.join("out.json")).unwrap();
    assert!(raw.contains("0.25000000000000000000000000001"));
    fixture.archive("other.3mf", &[(MAIN, MODEL)]);
    fixture.verify_geometry(&[], false);
    let equivalent = source.replace("0.25000000000000000000000000001", "25e-2");
    fixture.archive("in.3mf", &[(MAIN, &equivalent)]);
    fixture.verify_geometry(&[], true);
}

#[test]
fn accepts_prefixed_core_with_explicit_end_tags_and_selects_one_part() {
    let file = "3D/Objects/Part: 01.model";
    let xml = r#"<c:model xmlns:c="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
    <c:resources><c:object id="1"><c:mesh><c:vertices>
    <c:vertex x="0" y="0" z="0"></c:vertex><c:vertex x="1" y="0" z="0"/>
    <c:vertex x="0" y="1" z="0"/></c:vertices><c:triangles>
    <c:triangle v3="1" v1="0" v2="2" paint_color="123AB"></c:triangle>
    </c:triangles></c:mesh></c:object></c:resources></c:model>"#;
    let f = Fixture::new(&[(file, xml), (PART, "<invalid>")]);
    let m = &f.export(&["--member", file, "--object", "1"])["meshes"][0];
    assert_eq!(m["triangles"], json!([[0, 2, 1]]));
    assert_eq!(m["triangle_attributes"]["0"]["paint_color"], "123AB");
}

#[test]
fn local_comparison_tracks_units_but_excludes_build_placement() {
    let f = Fixture::new(&[(MAIN, MODEL)]);
    let moved = MODEL.replace("5 6 7", "8 9 10");
    f.archive("other.3mf", &[(MAIN, &moved)]);
    f.verify_geometry(&[], true);
    f.archive("other.3mf", &[(MAIN, &MODEL.replace("inch", "millimeter"))]);
    f.verify_geometry(&[], false);
}

#[test]
fn rejects_ambiguous_headers_and_repeated_lists() {
    for bad in [
        MODEL.replace("id=\"7\"", "id=\"7\" id=\"9\""),
        MODEL.replace("unit=\"inch\"", "unit=\"inch\" unit=\"meter\""),
        MODEL.replace("</vertices>", "</vertices><vertices/>"),
        MODEL.replace("<triangles>", "<triangles/><triangles>"),
    ] {
        let f = Fixture::new(&[(MAIN, &bad)]);
        f.reject(&[]);
        f.invoke(&["meshes", "in.3mf", "catalog.json"], false);
        f.invoke(&["verify-geometry", "in.3mf", "in.3mf"], false);
    }
}

#[test]
fn matches_by_identity_across_zip_reordering_and_decodes_xml_entities() {
    let alt = MODEL
        .replace("inch", "in&#99;h")
        .replace("id=\"7\"", "id=\"&#55;\"")
        .replace("0C", "&#52;");
    let f = Fixture::new(&[(MAIN, MODEL), (PART, &alt)]);
    f.archive("other.3mf", &[(PART, MODEL), (MAIN, MODEL)]);
    f.verify_geometry(&[], true);
    f.invoke(&["meshes", "in.3mf", "catalog.json"], true);
    let catalog: Value =
        serde_json::from_slice(&fs::read(f.0.join("catalog.json")).unwrap()).unwrap();
    assert_eq!(catalog["meshes"][1]["paint_color"]["4"], 1);
    let m = &f.export(&["--member", PART, "--object", "7"])["meshes"][0];
    assert_eq!(m["unit"], "inch");
    assert_eq!(m["triangle_attributes"]["1"]["paint_color"], "4");
    f.archive("other.3mf", &[(MAIN, MODEL)]);
    f.verify_geometry(&[], false);
    f.invoke(&["verify-geometry", "other.3mf", "in.3mf"], false);
}
