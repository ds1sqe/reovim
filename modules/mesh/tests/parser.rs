//! Pure mesh.parse values, never a live context or native file.
use reovim_kernel_interface::Rd;
use reovim_mesh_api::{mesh, mesh_open};
use reovim_sdk::{decode, encode};

fn parse(bytes: &[u8]) -> mesh::Snapshot {
    decode(
        &reovim_module_mesh::produce(encode(&mesh_open::Capture {
            source: Rd(42),
            generation: 7,
            bytes: bytes.to_vec(),
        }))
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn vertices_faces_comments_and_crlf_have_exact_meaning() {
    let model = parse(
        b"# mesh\r\nv -1 2 3\r\nv 4 5 6 # point\n\
                        v 0 0 0\nf 1 3 2\n",
    );
    assert!(model.valid && !model.pending);
    assert_eq!(model.source, Rd(42));
    assert_eq!(model.observed, 7);
    assert_eq!(model.accepted, 7);
    assert_eq!(
        model.vertices,
        vec![
            mesh::Vertex { x: -1.0, y: 2.0, z: 3.0 },
            mesh::Vertex { x: 4.0, y: 5.0, z: 6.0 },
            mesh::Vertex { x: 0.0, y: 0.0, z: 0.0 },
        ]
    );
    assert_eq!(model.faces, vec![mesh::Face { a: 0, b: 2, c: 1 }]);
    let empty = parse(b"# empty\n");
    assert!(empty.valid);
    assert!(empty.vertices.is_empty() && empty.faces.is_empty());
}

#[test]
fn malformed_nonfinite_and_bad_references_are_not_partial_geometry() {
    for line in [
        "v 1 2",
        "v 1 2 3 4",
        "v NaN 0 0",
        "v inf 0 0",
        "v 1000001 0 0",
        "f 0 1 1",
        "f -1 1 1",
        "f 1 1 2",
        "f +1 1 1",
        "g name",
        "f 1/1 1 1",
    ] {
        let model = parse(format!("v 0 0 0\n{line}\n").as_bytes());
        assert!(!model.valid, "{line}");
        assert_eq!(model.line, 2, "{line}");
        assert_eq!(model.accepted, 0);
        assert_ne!(model.error, "");
        assert!(model.vertices.is_empty() && model.faces.is_empty());
    }
    let invalid = parse(b"v 0 0 0\n\xff");
    assert_eq!(invalid.line, 2);
    assert_eq!(invalid.error, "invalid UTF-8");
}

#[test]
fn named_limits_refuse_before_accepting_an_excess_record() {
    let vertices = "v 0 0 0\n".repeat(1024);
    assert!(parse(vertices.as_bytes()).valid);
    let extra = parse(format!("{vertices}v 1 2 3\n").as_bytes());
    assert_eq!(extra.line, 1025);
    assert_eq!(extra.error, "NoSpace: too many vertices");
    let faces = format!("v 0 0 0\n{}", "f 1 1 1\n".repeat(2048));
    assert!(parse(faces.as_bytes()).valid);
    let extra = parse(format!("{faces}f 1 1 1\n").as_bytes());
    assert_eq!(extra.error, "NoSpace: too many faces");
    assert_eq!(extra.vertices, []);
    let edge = parse(b"v -1000000 1000000 0\n");
    assert!(edge.valid);
    let wire = encode(&mesh_open::Capture {
        source: Rd(42),
        generation: 7,
        bytes: vec![b' '; (1 << 20) + 1],
    });
    assert!(reovim_module_mesh::produce(wire).is_err());
}

#[test]
fn zero_generation_cannot_mean_both_valid_geometry_and_no_acceptance() {
    let input = mesh_open::Capture {
        source: Rd(42),
        generation: 0,
        bytes: b"v 1 2 3\n".to_vec(),
    };
    assert_eq!(
        reovim_module_mesh::produce(encode(&input)),
        Err(reovim_kernel_interface::Error::Invalid)
    );
}
