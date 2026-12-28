use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Case(PathBuf);

impl Case {
    fn new(data: impl AsRef<[u8]>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "any3d-stl-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).unwrap();
        fs::write(dir.join("input.stl"), data).unwrap();
        Self(dir)
    }

    fn run(&self, command: &str, output: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_any3d"))
            .current_dir(&self.0)
            .args([command, "input.stl", output])
            .output()
            .unwrap()
    }

    fn report(&self) -> Value {
        let output = self.run("inspect", "report.json");
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&fs::read(self.0.join("report.json")).unwrap()).unwrap()
    }

    fn reject_creation(&self) {
        assert!(!self.run("create", "out.3mf").status.success());
        assert!(!self.0.join("out.3mf").exists());
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const TRI: &str = "solid unit\r\nfacet normal 0 0 1\r\n outer loop\n vertex -1 0 0\n vertex 2.5e0 0 0\n vertex 0 1 0\n endloop\nendfacet\nendsolid unit\n";

fn tetra() -> Vec<u8> {
    let mut bytes = vec![0; 80];
    bytes[..5].copy_from_slice(b"solid");
    bytes.extend(4u32.to_le_bytes());
    let a = [0.0f32; 3];
    let b = [1.0, 0.0, 0.0];
    let c = [0.0, 1.0, 0.0];
    let d = [0.0, 0.0, 1.0];
    for face in [[a, c, b], [a, b, d], [a, d, c], [b, c, d]] {
        bytes.extend([0; 12]);
        for n in face.into_iter().flatten() {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend([0; 2]);
    }
    bytes[96..100].copy_from_slice(&(-0.0f32).to_le_bytes());
    bytes[132] = 1;
    bytes
}

#[test]
fn inspect_open_and_degenerate_ascii() {
    let case = Case::new(format!("\u{feff}{TRI}"));
    let report = case.report();
    assert_eq!(report["encoding"], "ascii");
    assert_eq!(report["units"], "unspecified");
    assert_eq!(report["triangles"], 1);
    assert_eq!(report["open_edges"], 3);
    assert_eq!(report["bbox"]["min"][0], -1.0);
    assert_eq!(report["bbox"]["size"][0], 3.5);
    case.reject_creation();

    let bad = TRI.replace("vertex 0 1 0", "vertex 0 0 0");
    let case = Case::new(format!("{TRI}{bad}"));
    let report = case.report();
    assert_eq!(report["triangles"], 2);
    assert_eq!(report["degenerate_triangles"], 1);
    case.reject_creation();
}

#[test]
fn binary_solid_header_creates_a_new_indexed_3mf() {
    let input = tetra();
    let case = Case::new(&input);
    let report = case.report();
    assert_eq!(report["encoding"], "binary");
    assert_eq!(report["triangles"], 4);
    assert_eq!(report["vertices"], 4);
    assert_eq!(report["triangles_with_attributes"], 1);
    assert_eq!(report["open_edges"], 0);
    let output = case.run("create", "out.3mf");
    assert!(output.status.success(), "{output:?}");
    let path = case.0.join("out.3mf");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let original = fs::read(&path).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&original)).unwrap();
    assert_eq!(zip.len(), 3);
    let mut read = |name: &str| {
        let mut s = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    };
    assert!(read("[Content_Types].xml").contains("3dmanufacturing-3dmodel+xml"));
    assert!(read("_rels/.rels").contains(r#"Target="/3D/3dmodel.model""#));
    let xml = read("3D/3dmodel.model");
    assert!(xml.contains(r#"unit="millimeter""#));
    assert_eq!(xml.matches("<vertex ").count(), 4);
    assert_eq!(xml.matches("<triangle ").count(), 4);
    assert!(xml.contains(r#"<triangle v1="0" v2="2" v3="3"/>"#));
    assert!(xml.contains(r#"<build><item objectid="1"/></build>"#));
    assert!(!case.run("create", "out.3mf").status.success());
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read(case.0.join("input.stl")).unwrap(), input);
}

#[test]
fn reject_corrupt_inputs_without_creating_output() {
    let mut nan = tetra();
    nan[96..100].copy_from_slice(&f32::NAN.to_le_bytes());
    let mut wrong_count = tetra();
    wrong_count[80..84].copy_from_slice(&u32::MAX.to_le_bytes());
    for data in [
        vec![],
        nan,
        wrong_count,
        tetra()[..283].to_vec(),
        TRI.replace("2.5e0", "inf").into_bytes(),
        TRI.replace("endloop", "vertex 0 0 0\nendloop").into_bytes(),
        TRI.replace("endsolid unit", "").into_bytes(),
        format!("{TRI}garbage").into_bytes(),
        format!("solid {}\n", "x".repeat(65536)).into_bytes(),
    ] {
        let case = Case::new(data);
        assert!(!case.run("inspect", "report.json").status.success());
        assert!(!case.0.join("report.json").exists());
        case.reject_creation();
    }
}

#[test]
fn reject_reversed_face_and_non_manifold_edges() {
    let mut data = tetra();
    for i in 0..12 {
        data.swap(108 + i, 120 + i);
    }
    let case = Case::new(data);
    assert_eq!(case.report()["inconsistent_edges"], 3);
    case.reject_creation();

    let case = Case::new(TRI.repeat(3));
    assert_eq!(case.report()["non_manifold_edges"], 3);
    case.reject_creation();
}

#[test]
fn ascii_tetrahedron_round_trips_through_the_existing_property_reader() {
    let mut data = String::from("solid\n");
    for vertices in [
        "vertex 0 0 0 vertex 0 1 0 vertex 1 0 0",
        "vertex 0 0 0 vertex 1 0 0 vertex 0 0 1",
        "vertex 0 0 0 vertex 0 0 1 vertex 0 1 0",
        "vertex 1 0 0 vertex 0 1 0 vertex 0 0 1",
    ] {
        data.push_str(&format!(
            "facet normal 0 0 0 outer loop {vertices} endloop endfacet\n"
        ));
    }
    data.push_str("endsolid");
    let case = Case::new(data);
    assert!(case.run("create", "out.3mf").status.success());
    for cmd in ["pack", "verify"] {
        let output = Command::new(env!("CARGO_BIN_EXE_any3d"))
            .current_dir(&case.0)
            .args([cmd, "out.3mf", "out.props"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}
