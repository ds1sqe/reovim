//! A Hex view over a text that another Client never stops editing.

use super::Scene;
use super::common::restless;

/// An edit in the view lands where it was made, or the row refuses it.
#[test]
fn a_view_opens_beside_a_peer_without_rest() {
    for size in [200, 68_000_000] {
        let mut scene = Scene::sized("hex-restless", size, false);
        let edits = restless(&scene.rig, 1);
        edits.set(true);
        scene.go(":mount hex<CR>");
        edits.set(false);
        if size > 200 {
            // All pages are of one revision, which this peer lets nobody
            // have. The row says so, and it is asked again.
            let said = scene.editor.message();
            assert_eq!(said, "mount: Stale");
            scene.go(":mount hex<CR>");
        }
        let shown = scene.editor.text();
        assert!(shown.starts_with("00000000: "), "{size} {shown:.40}");
        let before = scene.source_byte(0);
        scene.go("10lrF");
        let said = scene.editor.message();
        let refused = said.starts_with("W12");
        let after = if refused { before } else { before & 15 | 0xf0 };
        assert_eq!(scene.source_byte(0), after, "{size} {said}");
        scene.go(":e!<CR>");
        let row = format!("00000000: {:02x}", scene.source_byte(0));
        let shown = scene.editor.text();
        assert!(shown.starts_with(&row), "{size} {shown:.40}");
        scene.go("0lllllllllllrE");
        assert_eq!(scene.source_byte(0) & 15, 14, "{size}");
    }
}
