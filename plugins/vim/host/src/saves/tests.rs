use reovim_kernel_interface::{
    Decl, DriverId, Error, Flags, Handle, Hash, Kind, Op, Out, Outcome, Rd,
    Reply, Rights, Token,
};

#[test]
fn pinned_save_names_the_attribute_and_how_to_save_the_edit() {
    use reovim_fs_api::{KEEP_GROUP, KEEP_MODE, KEEP_OWNER};
    for (cause, attribute) in
        [(KEEP_OWNER, "owner"), (KEEP_GROUP, "group"), (KEEP_MODE, "mode")]
    {
        assert_eq!(
            super::refusals::pinned_refusal(cause).unwrap(),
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
        super::refusals::pinned_refusal(&cause).unwrap(),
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
    for error in [super::Error::Busy, super::Error::Cancelled] {
        let ask = || Err::<Option<u64>, _>(error);
        let found = editor.found(&host.own(), ask);
        assert_eq!(found, Err(super::Error::Busy), "the server speaks again");
    }
}

/// Calls that give up `left` asks of one method, and then answer.
struct GivesUp<'a> {
    calls: &'a dyn super::Calls,
    ask: (Hash, u16),
    left: core::cell::Cell<u8>,
}

impl super::Calls for GivesUp<'_> {
    fn register(
        &self,
        driver: DriverId,
        parent: Rd,
        name: Option<&str>,
    ) -> Result<Rd, Error> {
        self.calls.register(driver, parent, name)
    }
    fn name(&self, rd: Rd, name: Option<&str>) -> Result<(), Error> {
        self.calls.name(rd, name)
    }
    fn report(&self, rd: Rd, flags: Flags, apis: &[Decl]) -> Result<(), Error> {
        self.calls.report(rd, flags, apis)
    }
    fn unregister(&self, rd: Rd) -> Result<(), Error> {
        self.calls.unregister(rd)
    }
    fn changed(&self, rd: Rd, kind: Kind) -> Result<(), Error> {
        self.calls.changed(rd, kind)
    }
    fn done(&self, token: Token, outcome: Outcome) -> Result<(), Error> {
        self.calls.done(token, outcome)
    }
    fn open(&self, rd: Rd, rights: Rights) -> Result<Handle, Error> {
        self.calls.open(rd, rights)
    }
    fn submit(&self, op: Op) -> Reply<Out> {
        if let Op::Call { api, method, .. } = &op
            && (*api, *method) == self.ask
            && let Some(left) = self.left.get().checked_sub(1)
        {
            self.left.set(left);
            return Reply::err(Error::Cancelled);
        }
        self.calls.submit(op)
    }
}

/// The asks `ask` are given up and the server answers from then on. No
/// write goes over what `change` made, and the next one tells of it.
fn asked_in_vain(
    name: &str,
    asks: &[((Hash, u16), u8, Error)],
    change: impl Fn(&reovim_rig::Rig),
    row: &str,
) {
    let (rig, editor, host, mut tui) = crate::macro_queue_tests::scene(name);
    reovim_rig::typed(&mut tui, "rZ");
    change(&rig);
    let theirs = rig.disk("a");
    let ctx = host.own();
    for &(ask, left, error) in asks {
        let calls = GivesUp { calls: &ctx, ask, left: left.into() };
        assert_eq!(editor.save(&calls, "", true), Err(error));
        assert_eq!(calls.left.get(), 0, "each ask was given up");
        assert!(editor.writing.borrow().is_none(), "a save began");
        assert_eq!(rig.disk("a"), theirs);
    }
    assert_eq!(editor.save(&ctx, "", true), Ok(false));
    assert!(editor.message().contains(row), "{}", editor.message());
    assert_eq!(rig.disk("a"), theirs);
    reovim_rig::typed(&mut tui, ":w!<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("a"), b"Zbc\n", "{row} was told");
}

#[test]
fn a_change_on_the_disk_asked_for_in_vain_is_not_written_over() {
    let asks = [((reovim_client_api::outside::hash(), 0), 2, Error::Busy)];
    let change = |rig: &reovim_rig::Rig| rig.file("a", b"theirs\n");
    asked_in_vain("vain-disk", &asks, change, "changed since reading it");
}

/// The last ask is for the advice of W12, which then is on no row.
#[test]
fn an_edit_elsewhere_asked_for_in_vain_is_not_written_over() {
    use reovim_text_api::{history, open, text};
    let asks = [
        ((history::hash(), 4), 2, Error::Busy),
        ((reovim_client_api::outside::hash(), 5), 1, Error::Cancelled),
    ];
    let change = |rig: &reovim_rig::Rig| {
        let mut peer = rig.client();
        let source = peer.resolve("/module/fs/root/a").unwrap();
        let opener = peer.resolve("/module/text/open").unwrap();
        let h = peer.open(opener, Rights::WRITE).unwrap();
        let buffer = open::Call(peer.tree(), h).open(source).unwrap();
        let h = peer.open(buffer, Rights::WRITE).unwrap();
        let edit = text::Edit { at: 0, len: 0, text: "PEER ".into() };
        text::Call(peer.tree(), h).replace(edit).unwrap();
    };
    asked_in_vain("vain-edit", &asks, change, "W12: ");
}

#[test]
fn an_escaped_name_is_read_back() {
    let ends = ["a", "!a", ">a", ">>a", "$A", "%", "a!", "a\\$b", "#\\"];
    for name in ends
        .iter()
        .flat_map(|end| (0..4).map(move |count| "\\".repeat(count) + end))
    {
        let typed = super::escaped(&name);
        assert_eq!(super::file_name(&typed), Ok(name), "{typed}");
    }
}

#[test]
fn a_silent_server_is_named_within_80_columns() {
    use super::stop::{SILENT, unanswered, unheard};
    // A Hangul syllable takes two cells.
    for (name, cells) in [("a/long/name", 1), ("긴이름", 2)] {
        let long = name.repeat(9);
        let long = long.as_str();
        let rows = [
            unanswered(&[long]),
            unanswered(&[long, long]),
            unanswered(&[long; 100]),
            unheard(long),
        ];
        for row in rows {
            let wide = row.chars().filter(|&letter| letter >= '가').count();
            assert!(row.ends_with(SILENT), "{row}");
            assert!(row.chars().count() + wide * (cells - 1) <= 80, "{row}");
            assert!(row.contains(&name[name.len() - 3..]), "{row}");
        }
    }
    let short = unanswered(&["\"one\"", "\"other\""]);
    assert!(short.contains("\"one\", \"other\": "), "{short}");
}
