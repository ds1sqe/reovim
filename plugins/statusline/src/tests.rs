use reovim_kernel_interface::{Flags, Info};
use reovim_sdk::progress::Progress;

use super::progress_text;

#[test]
fn progress_uses_three_places_and_its_own_timestamps() {
    let info = Info {
        name: None,
        flags: Flags::READ,
        ctime: 0,
        mtime: 400_000_000,
        atime: 0,
        apis: alloc::vec![],
    };
    assert_eq!(
        progress_text(
            "search",
            &info,
            &Progress { done: 12_329, total: 100_000 }
        ),
        "SEARCHING 12.329% ~3s",
    );
    assert_eq!(
        progress_text("search", &info, &Progress { done: 12_329, total: 0 }),
        "SEARCHING 12329",
    );
    assert_eq!(
        progress_text("search", &info, &Progress { done: 10, total: 10 }),
        "",
    );
}
