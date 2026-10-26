//! Mesh values and admission bounds through the public declaration.
use reovim_kernel_interface::{Rd, Rights, value};
use reovim_mesh_api::{mesh, mesh_open};
use reovim_sdk::{Typed as _, decode, encode};

fn snapshot() -> mesh::Snapshot {
    mesh::Snapshot {
        source: Rd(42),
        observed: 9,
        accepted: 8,
        pending: false,
        valid: false,
        line: 3,
        error: "face references an unknown vertex".into(),
        vertices: vec![mesh::Vertex { x: 1.0, y: -2.0, z: 3.0 }],
        faces: vec![mesh::Face { a: 0, b: 0, c: 0 }],
    }
}

#[test]
fn snapshot_preserves_identity_generation_geometry_and_failure() {
    let value = snapshot();
    assert_eq!(decode::<mesh::Snapshot>(&encode(&value)), Ok(value));
    let capture = mesh_open::Capture {
        source: Rd(42),
        generation: 9,
        bytes: b"v 1 -2 3\n".to_vec(),
    };
    assert_eq!(decode::<mesh_open::Capture>(&encode(&capture)), Ok(capture));
    for method in mesh_open::decl().methods {
        assert_eq!(method.right, Rights::WRITE);
    }
}

#[test]
fn named_maximum_record_fits_one_read_and_rejects_excess_elements() {
    let mut value = snapshot();
    value.vertices = vec![mesh::Vertex { x: 1.0, y: -2.0, z: 3.0 }; 1024];
    value.faces = vec![mesh::Face { a: 0, b: 1, c: 2 }; 2048];
    value.error = "e".repeat(512);
    assert!(encode(&value).len() <= 65_536);
    assert!(value::fits(&encode(&value), &mesh::Snapshot::ty()));
    value.vertices.push(mesh::Vertex { x: 0.0, y: 0.0, z: 0.0 });
    assert!(!value::fits(&encode(&value), &mesh::Snapshot::ty()));
    let too_large = mesh_open::Capture {
        source: Rd(42),
        generation: 1,
        bytes: vec![0; (1 << 20) + 1],
    };
    assert!(!value::fits(&encode(&too_large), &mesh_open::Capture::ty()));
}
