#[test]
fn pinned_save_names_the_attribute_and_how_to_save_the_edit() {
    use reovim_fs_api::{KEEP_GROUP, KEEP_MODE, KEEP_OWNER};
    for (cause, attribute) in
        [(KEEP_OWNER, "owner"), (KEEP_GROUP, "group"), (KEEP_MODE, "mode")]
    {
        assert_eq!(
            super::pinned_refusal(cause).unwrap(),
            alloc::format!(
                "E212: Can't open file for writing: Cannot keep the file's \
                 {attribute}. Use :w OTHERNAME to save under another name"
            )
        );
    }
}

#[test]
fn second_name_after_staging_refuses_and_removes_the_copy() {
    extern crate std;
    use super::{Calls, Rights, decode, ops, store};
    use reovim_sdk::{cell, walk::ROOT};
    use std::time::Instant;

    let rig = reovim_rig::Rig::new("second-name-before-seal");
    rig.file("file", b"original");
    let host = rig.host();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let source = cell::resolve(ctx, ROOT, "/module/fs/root/file").unwrap();
    let handle = ctx.open(source, Rights::WRITE).unwrap();
    let job = store::staging::Call(&mut ctx, handle).begin(3).unwrap();
    ops::close(ctx, handle).unwrap();
    let held = ctx.open(job, Rights::READ.union(Rights::WRITE)).unwrap();
    ops::write(ctx, held, 0, b"new".to_vec()).unwrap();

    let path = rig.dir().join("file");
    let deadline = Instant::now() + reovim_rig::DISK_WAIT;
    let temp = loop {
        if let Some(temp) = rig.staged("file")
            && std::fs::read(&temp).is_ok_and(|bytes| bytes == b"new")
        {
            break temp;
        }
        assert!(Instant::now() < deadline, "copy never staged");
        std::thread::yield_now();
    };
    std::fs::hard_link(&path, rig.dir().join("other")).unwrap();
    store::staged::Call(&mut ctx, held).seal().unwrap();
    let cause = loop {
        let bytes = ops::read(ctx, held, 0, store::STATUS_BYTES).unwrap();
        let status: store::Status = decode(&bytes).unwrap();
        if status.done {
            break status.error;
        }
        assert!(Instant::now() < deadline, "save never completed");
        std::thread::yield_now();
    };
    ops::close(ctx, held).unwrap();
    assert_eq!(
        super::pinned_refusal(&cause).unwrap(),
        alloc::format!(
            "E212: Can't open file for writing: {} has other names and is too \
             large to be written over in place. Use :w OTHERNAME to save \
             under another name",
            path.display()
        )
    );
    assert_eq!(rig.disk("file"), b"original");
    assert_eq!(rig.disk("other"), b"original");
    assert!(!temp.try_exists().unwrap());
}

#[test]
fn a_recovery_notice_names_the_file_or_says_file() {
    use super::{Named, file_error};
    use reovim_fs_api::{MODE_CHANGED, PART_WRITTEN};
    let named = Named { relative: None, absolute: Some("/d/f".into()) };
    assert_eq!(
        file_error(&named, &alloc::format!("{PART_WRITTEN}c~")),
        "E212: Can't open file for writing: /d/f is part written; \
         the whole text is in c~"
    );
    let unnamed = Named::default();
    assert_eq!(
        file_error(&unnamed, MODE_CHANGED),
        "E212: Can't open file for writing: the mode of File changed"
    );
}

/// An ask that was given up says nothing of what a write would go over.
#[test]
fn what_a_write_goes_over_is_asked_again() {
    use core::cell::Cell;

    let rig = reovim_rig::Rig::new("asked-again");
    let host = rig.host();
    let editor = super::Editor::new();
    editor.on_command(|_| ());
    let asked = Cell::new(0);
    for (first, found) in [
        (super::Error::Busy, Some(7)),
        (super::Error::Cancelled, Some(7)),
        (super::Error::Gone, None),
    ] {
        asked.set(0);
        let ask = || match asked.replace(1) {
            0 => Err(first),
            _ => Ok(Some(7)),
        };
        assert_eq!(editor.found(&host.own(), ask), Ok(found), "{first:?}");
    }
}
