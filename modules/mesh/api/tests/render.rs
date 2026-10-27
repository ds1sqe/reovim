//! Committed bindings follow the public typed declarations.
#[test]
fn declarations_render_reproducibly() {
    assert_eq!(
        include_str!("../mesh.mesh_open.fipe"),
        reovim_mesh_api::mesh_open::text("mesh")
    );
    assert_eq!(
        include_str!("../mesh.mesh.fipe"),
        reovim_mesh_api::mesh::text("mesh")
    );
}
