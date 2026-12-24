#![no_std]
#![forbid(unsafe_code)]
//! The apis the text Module publishes, for it and for whoever calls
//! them: the bytes both sides hash are these declarations'.

extern crate alloc;

use reovim_fs_api::entry;
use reovim_kernel_interface::{Calls, Error, Flags, Rd, Rights};
use reovim_sdk::{cell, declare, ops, store, walk::ROOT};

declare! {
    /// `/module/text/open`: a Buffer over any rd, or over nothing:
    /// `new` makes one that is empty and cannot save. Opening another
    /// name of a loaded file returns its Buffer. The Buffer's `source`
    /// child names the Resource used to publish it.
    ///
    /// `intend` tells the path a Buffer over nothing is for. `unsaved`
    /// lists the Buffers whose text their source has not, and those held
    /// for a path that has no source yet. `holders` counts the `LINK`
    /// handles on one, which end with their link: a Client keeps one
    /// for each draft; one that told [`leave`] it goes does not count. A
    /// source that is not there is `Rd::NONE`.
    /// `saving` says that a running save takes the text to its source;
    /// if that save fails, the text is listed without it.
    /// Version 2 adds the two.
    ///
    /// ```
    /// use reovim_text_api::open;
    /// assert_eq!(open::decl().method(2).unwrap().name, "unsaved");
    /// ```
    api open ver 2 {
        0 open(source: Rd) -> Rd: WRITE;
        1 new() -> Rd: WRITE;
        2 unsaved() -> [Unsaved; 1024]: READ;
        3 intend(intent: Intent) -> (): WRITE;
    }
    record Unsaved {
        buffer: Rd, source: Rd, path: utf8(4096), holders: u32,
        saving: bool
    }
    record Intent { buffer: Rd, path: utf8(4096) }
}

declare! {
    /// On a `LINK` handle of a Buffer: may this holder go without losing
    /// the text? `own` handles on the Buffer go with it, this one among
    /// them. `false` where the text is not saved and nobody else holds it
    /// who stays. Otherwise the holder counts as gone, for `unsaved` too,
    /// until it asks again: 0 tells that it stays after all. So of two
    /// that leave at once the second is told that it is the last.
    ///
    /// ```
    /// use reovim_text_api::leave;
    /// assert_eq!(leave::decl().method(0).unwrap().name, "leave");
    /// ```
    api leave ver 1 {
        0 leave(own: u32) -> bool: READ;
    }
}

declare! {
    /// Beside `open`: where opening or reading `source` again is
    /// `NoSpace`, `leaving` says what the caller has to close for it.
    ///
    /// `going` are the first of the sources `held`, its own, that are
    /// enough, or none where all are too few. One with an unsaved text
    /// or that another holds too is never among them. One whose file
    /// changed since goes after the others. It stays when it was changed
    /// and saved here before, and so does one whose file cannot be read,
    /// as the text may be the last copy. `stays` names the largest of
    /// these where they are what is missing, or is `NONE`. Opened
    /// again, each still shows its text, but for one whose file is past
    /// 64 MiB; it can go once its file has a text read or saved here.
    ///
    /// ```
    /// use reovim_text_api::leaving;
    /// assert_eq!(leaving::decl().method(0).unwrap().name, "leaving");
    /// ```
    api leaving ver 1 {
        0 leaving(ask: Ask) -> Left: WRITE;
    }
    record Ask { source: Rd, held: [Rd; 1024] }
    record Left { going: [Rd; 1024], stays: Rd }
}

declare! {
    #[allow(unused_imports)]
    /// `/module/text/open`: whether a Buffer over `source` holds text that
    /// is not saved, held by a Client or not. It goes by the Resource
    /// alone, whatever stands at its path now.
    ///
    /// ```
    /// use reovim_text_api::unsaved;
    /// assert_eq!(unsaved::decl().method(0).unwrap().name, "over");
    /// ```
    api unsaved ver 1 {
        0 over(source: Rd) -> bool: WRITE;
    }
}

/// Whether `rd` is shown as a listing.
///
/// It is when a Container stands there now, unless a Buffer over it holds
/// unsaved text. Such text is reached
/// by its name also while a directory is in the place of its file. Where
/// nothing stands any more, a name that was a file's is a file's again.
///
/// # Errors
/// As `Op::Info`, and as [`unsaved`] for a Container.
pub fn lists(ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
    let directory = if let Some(directory) = directory(ctx, rd)? {
        directory
    } else {
        let info = ops::info(ctx, rd)?;
        info.flags.contains(Flags::CONTAINER)
            && !info.apis.contains(&store::hash())
    };
    Ok(directory && !unsaved_over(ctx, rd)?)
}

/// Whether a directory stands at the path of `rd` now. `None` for what is
/// no file of a file system, and for a path where nothing stands.
///
/// # Errors
/// As `Op::Info` and `Op::Open`.
pub fn directory(mut ctx: &dyn Calls, rd: Rd) -> Result<Option<bool>, Error> {
    if !ops::info(ctx, rd)?.apis.contains(&entry::hash()) {
        return Ok(None);
    }
    let h = ctx.open(rd, Rights::READ)?;
    let found = entry::Call(&mut ctx, h).inspect();
    ops::close(ctx, h)?;
    Ok(found.ok().map(|entry| matches!(entry, entry::Entry::Directory(_))))
}

/// Whether a pipe, a socket or a device is at the path of `rd` now. It has
/// no text to open, and a save does not write over it.
pub fn special(mut ctx: &dyn Calls, rd: Rd) -> bool {
    let known =
        ops::info(ctx, rd).is_ok_and(|info| info.apis.contains(&entry::hash()));
    let Some(h) = known.then(|| ctx.open(rd, Rights::READ).ok()).flatten()
    else {
        return false;
    };
    let found = entry::Call(&mut ctx, h).inspect();
    let _ = ops::close(ctx, h);
    found == Ok(entry::Entry::Special)
}

fn unsaved_over(mut ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
    let Ok(factory) = cell::resolve(ctx, ROOT, "/module/text/open") else {
        return Ok(false);
    };
    let h = ctx.open(factory, Rights::WRITE)?;
    let over = unsaved::Call(&mut ctx, h).over(rd);
    ops::close(ctx, h)?;
    match over {
        // An older Server lacks the call: its directories still open.
        Err(Error::Unsupported) => Ok(false),
        over => over,
    }
}

declare! {
    /// Every Buffer: the edits of one call are one state; `expected`
    /// is the head revision the caller saw, 0 for any, and a different
    /// one is `Stale`. What makes one insert one undo step is the
    /// draft a Client holds, which sends a session as one call.
    api text ver 1 {
        0 replace(edit: Edit) -> (): WRITE;
        1 replace_many(many: Many) -> (): WRITE;
    }
    record Edit { at: u64, len: u64, text: utf8(1 << 20) }
    record Many { expected: u64, edits: [Edit; 256] }
}

/// The most states a History keeps: the bound of [`history::Tree`].
///
/// A state made past it takes the place of the oldest one that is not
/// head, not published and not what a running save will publish.
///
/// ```
/// use reovim_sdk::{Typed, dynamic, encode};
/// use reovim_text_api::{HISTORY_STATES, history};
/// let node = |id| history::Node { id, parent: id - 1, label: "x".into() };
/// let nodes = (1..=u64::from(HISTORY_STATES)).map(node).collect();
/// let mut tree = history::Tree { nodes, head: 1, published: 1 };
/// let declared = history::Tree::ty();
/// assert!(dynamic::decode(&declared, &encode(&tree)).is_ok());
/// tree.nodes.push(node(4097));
/// assert!(dynamic::decode(&declared, &encode(&tree)).is_err());
/// ```
pub const HISTORY_STATES: u32 = 4096;

/// The label of a state that took in the change of a dropped one: one
/// step to or from its parent is then more than one change.
///
/// ```
/// use reovim_text_api::{SEVERAL, history};
/// let node = history::Node { id: 7, parent: 1, label: SEVERAL.into() };
/// assert_eq!(node.label, "several");
/// ```
pub const SEVERAL: &str = "several";

declare! {
    use crate::HISTORY_STATES;
    /// Revisions count from 1. A zero parent or `published` means none.
    /// `current` reads the same head and published revision as `tree`
    /// without its nodes. A draft includes the revision its edits predict.
    ///
    /// A `Tree` holds at most 4,096 nodes (`HISTORY_STATES`). A state made
    /// past that takes the place of the oldest one that is not head, not
    /// published, not what a running save will publish and not the
    /// unsaved head a `LINK` handle was opened on. So do a state, an
    /// opened text and a reload that need more bytes than are left; they
    /// may also take the oldest ones of another Buffer, but never the
    /// last one made there, and there is no event for that. So ids
    /// ascend, may have gaps and are never reused, and a tree may have
    /// more than one root: a node's parent is its closest kept ancestor,
    /// or zero when none is kept. `undo` stops at each root. A node that
    /// hangs from another parent than it was made on is labelled
    /// `SEVERAL`: an `undo` of it takes back the dropped ones too.
    ///
    /// ```
    /// use reovim_sdk::Typed;
    /// use reovim_text_api::history;
    /// let decl = history::decl();
    /// let read = decl.method(4).unwrap();
    /// assert_eq!(read.name, "current");
    /// assert_eq!(read.output, history::Current::ty());
    /// ```
    api history ver 2 {
        0 tree() -> Tree: READ;
        1 goto(rev: u64) -> (): WRITE;
        2 undo() -> (): WRITE;
        3 redo() -> (): WRITE;
        4 current() -> Current: READ;
    }
    record Tree { nodes: [Node; HISTORY_STATES], head: u64, published: u64 }
    record Node { id: u64, parent: u64, label: utf8(16) }
    record Current { head: u64, published: u64 }
}

declare! {
    use crate::text::Many;
    #[allow(unused_imports)]
    /// Edits and steps from the head that the caller saw, 0 for any; from
    /// another one they are `Stale` and nothing moves. A Buffer has it
    /// beside [`text`](crate::text) and [`history`](crate::history); one
    /// of an older Server has those two alone.
    ///
    /// `step` is `undo` when `back` is set and `redo` otherwise.
    /// `replace_many` is the one of `text` and answers the revision it
    /// made, which is not one past the head after another Client's undo.
    ///
    /// ```
    /// use reovim_sdk::Typed;
    /// let decl = reovim_text_api::seen::decl();
    /// assert_eq!(decl.method(0).unwrap().name, "step");
    /// assert_eq!(decl.method(1).unwrap().output, u64::ty());
    /// ```
    api seen ver 1 {
        0 step(step: Step) -> (): WRITE;
        1 replace_many(many: Many) -> u64: WRITE;
    }
    record Step { expected: u64, back: bool }
}

declare! {
    use reovim_sdk::store::ERROR_BYTES;
    /// Every Buffer: the head written back to the source. `save_as`
    /// writes it to another rd instead; a Buffer over nothing takes
    /// that rd as its source and goes on as its Buffer, which is what
    /// `:w NAME` on a scratch Buffer asks for.
    /// `start_save` and `start_save_as` capture `expected` (0 accepts
    /// the current head) and return a READ job cell immediately. Reading
    /// the job pumps completion without waiting; Modify announces its
    /// terminal Status. Only durable success publishes the captured
    /// revision. Keep a reader open until the result is collected.
    /// Closing releases the job. `error` is empty on success, otherwise
    /// the store or Buffer cause. `revision` is 0 until capture is confirmed,
    /// then stays the captured revision through completion or failure.
    /// Synchronous methods retain their meaning.
    /// `guarded` refuses a target that another program changes after the
    /// save starts, with the error `SourceChanged`.
    /// `directory` carries the store status through publication. It
    /// names the first directory made on success, the failed directory
    /// on a directory refusal, or an empty path for neither.
    /// `partial` carries the store's name for an earlier partial copy
    /// still present after success. Otherwise it is empty.
    /// `cancel(job)` requires WRITE on the Buffer that started the job.
    /// It returns true only if it stopped an unsealed save. The job
    /// stays readable with `done` set and error `cancelled`. A sealed
    /// or finished write returns false and keeps its real result.
    /// Whole-byte writes are sealed from the start.
    /// A Client waiting for capture or unable to ask the server in
    /// this frame can return `Busy`, leaving the job unchanged.
    /// `start_save` and `start_save_as` on a Buffer answer `Busy` while
    /// another save or a refresh of it runs, or the store has no writer
    /// free. A Client's draft answers with a job that waits for it.
    /// These two check nothing, so a file is saved by them only where it
    /// has no `write_guard`. Another version of that api comes with another
    /// one of this, or an older Client would save without any check.
    ///
    /// ```
    /// use reovim_text_api::publish;
    /// assert_eq!(publish::decl().method(4).unwrap().name, "cancel");
    /// ```
    api publish ver 6 {
        0 save() -> (): WRITE;
        1 save_as(target: Rd) -> (): WRITE;
        2 start_save(expected: u64) -> Rd: WRITE;
        3 start_save_as(request: SaveAs) -> Rd: WRITE;
        4 cancel(job: Rd) -> bool: WRITE;
    }
    record SaveAs { expected: u64, target: Rd, guarded: bool }
    record Status {
        done: bool, error: utf8(ERROR_BYTES), revision: u64,
        directory: utf8(4096), partial: utf8(4096)
    }
}

/// Maximum size of a published save status, including its u64 revision.
///
/// ```
/// use reovim_text_api::{publish, SAVE_STATUS_BYTES};
/// let saved = publish::Status {
///     done: true, error: String::new(), revision: 3,
///     directory: "/notes".into(), partial: "note.123.1~".into(),
/// };
/// assert!(reovim_sdk::encode(&saved).len() <= SAVE_STATUS_BYTES as usize);
/// ```
pub const SAVE_STATUS_BYTES: u32 = reovim_sdk::store::STATUS_BYTES + 8;

/// The job stopped before its bytes could be installed.
///
/// ```
/// assert_eq!(reovim_text_api::SAVE_CANCELLED, "cancelled");
/// ```
pub const SAVE_CANCELLED: &str = "cancelled";

/// Nanoseconds between two tries of a save that was answered `Busy`.
/// The requests of its Client that have nothing to do with it run
/// between them, and nobody sees the write start this much later.
///
/// ```
/// assert_eq!(reovim_text_api::SAVE_RETRY, 50_000_000);
/// ```
pub const SAVE_RETRY: u64 = 50_000_000;

declare! {
    /// Guarded raw Buffer access. Bounds and atomicity are owned by
    /// `modules/text/api/bytes.md`; these declarations add no provider.
    api bytes ver 1 {
        0 snapshot() -> Snapshot: READ;
        1 read(request: Read) -> [u8; 65536]: READ;
        2 replace(request: Replace) -> u64: WRITE;
    }
    record Snapshot { revision: u64, length: u64 }
    record Read { expected: u64, at: u64, len: u32 }
    record Replace { expected: u64, edits: [Edit; 256] }
    record Edit { at: u64, len: u64, bytes: [u8; 65536] }
}

declare! {
    /// Guarded external-source refresh; see `modules/text/api/refresh.md`.
    /// Start performs no source read. Retain a READ job handle and read
    /// its encoded Status to advance one bounded step without waiting.
    api refresh ver 1 {
        0 start(expected: u64) -> Rd: WRITE;
    }
    record Status {
        done: bool, error: utf8(16), revision: u64, changed: bool
    }
}

declare! {
    /// `/module/NAME/open`: an independent derived view over a Buffer.
    /// Lease and invalidation rules: `modules/text/api/source-view.md`.
    api source_view ver 1 {
        0 open(source: Rd) -> Rd: WRITE;
    }
}

declare! {
    /// Optional bounded canonical corrections after an accepted edit.
    /// Token and overwrite rules: `modules/text/api/readback.md`.
    api readback ver 1 {
        0 changed(expected: u64) -> Changed: READ;
    }
    record Changed { revision: u64, length: u64, edits: [Patch; 256] }
    record Patch { at: u64, text: utf8(65536) }
}

declare! {
    use crate::bytes::Edit;
    use crate::text::Many;

    /// What an edit of a view would do to its source, with nothing
    /// changed: `modules/text/api/source-view.md`.
    ///
    /// ```
    /// use reovim_text_api::{text, translate};
    ///
    /// // A hex view has the first byte's high digit in column 10.
    /// let digit = text::Edit { at: 10, len: 1, text: "7".into() };
    /// let change = text::Many { expected: 1, edits: vec![digit] };
    /// // `translate::Call(&mut ctx, view).source_edits(change)` answers
    /// // `Edit { at: 0, len: 1, bytes }`, with the whole byte.
    /// # assert_eq!(translate::decl().methods[0].name, "source_edits");
    /// ```
    api translate ver 1 {
        0 source_edits(change: Many) -> [Edit; 256]: READ;
    }
}

declare! {
    #[allow(unused_imports)]
    /// Optional fixed-row UTF-8 presentation, with bounded page reads.
    ///
    /// Generation is nonzero and scoped to this Resource, independently
    /// of another Resource's History or content generation. Every row has
    /// exactly stride bytes, including its final LF. Length is rows*stride.
    /// Pages contain at most 256 rows and 65,536 UTF-8 bytes. Zero expected
    /// is Invalid; a changed generation is Stale. First may equal rows for
    /// an empty page, never exceed it. Consumers keep global byte positions
    /// and retain bounded windows instead of reading the presentation whole.
    api pages ver 1 {
        0 snapshot() -> Shape: READ;
        1 read(page: Page) -> Window: READ;
    }
    record Shape { generation: u64, length: u64, rows: u64, stride: u32 }
    record Page { expected: u64, first: u64, count: u32 }
    record Window { generation: u64, first: u64, text: utf8(65536) }
}

declare! {
    #[allow(unused_imports)]
    /// Start a save against the last observed version of the Buffer's source.
    /// Reading the returned job gives `publish::Status` v3.
    /// An immediate refusal returns Rd::NONE. A deferred refusal reports
    /// [`SOURCE_CHANGED`](crate::SOURCE_CHANGED) or
    /// [`SOURCE_READ_ONLY`](crate::SOURCE_READ_ONLY) in the job status.
    /// A large save checks the version once more before it is sealed.
    /// `start_over` and `write_partial` are for a forced write. They go over
    /// a read-only file, and over a change only at the version `told`, which
    /// somebody was told of. 0 tells of none.
    /// A view of another shape may pass `start` on to its source and
    /// answers `write_partial` with Unsupported.
    /// A partial write to that source updates its observed version upon
    /// completion without publishing a revision. Read its job as
    /// [`publish::Status`](crate::publish::Status).
    ///
    /// ```
    /// use reovim_text_api::write_guard;
    /// assert_eq!(write_guard::decl().method(0).unwrap().name, "start");
    /// ```
    api write_guard ver 3 {
        0 start(expected: u64) -> Rd: WRITE;
        1 write_partial(request: Partial) -> Rd: WRITE;
        2 start_over(request: Over) -> Rd: WRITE;
    }
    record Partial { told: u64, bytes: [u8; u32::MAX] }
    record Over { expected: u64, told: u64 }
}

declare! {
    pub use reovim_fs_api::entry::Identity;
    #[allow(unused_imports)]
    /// A Buffer holds a file under another name if the identity captured
    /// at load or publication matches and its source still names that file.
    /// A failed source recheck answers false.
    ///
    /// ```
    /// use reovim_text_api::file;
    /// assert_eq!(file::decl().method(0).unwrap().name, "holds");
    /// ```
    api file ver 1 {
        0 holds(target: Identity) -> bool: READ;
    }
}

/// Machine-readable publish status when a guarded save found an outside edit.
///
/// ```
/// use reovim_text_api::{publish, SOURCE_CHANGED};
/// let status = publish::Status {
///     done: true, error: SOURCE_CHANGED.into(), revision: 2,
///     directory: String::new(),
///     partial: String::new(),
/// };
/// assert_eq!(status.error, SOURCE_CHANGED);
/// ```
pub const SOURCE_CHANGED: &str = reovim_sdk::store::CHANGED;

/// Machine-readable publish status for a write-protected source.
///
/// ```
/// use reovim_text_api::{publish, SOURCE_READ_ONLY};
/// let status = publish::Status {
///     done: true, error: SOURCE_READ_ONLY.into(), revision: 2,
///     directory: String::new(),
///     partial: String::new(),
/// };
/// assert_eq!(status.error, "SourceReadOnly");
/// ```
pub const SOURCE_READ_ONLY: &str = "SourceReadOnly";

declare! {
    /// Check the version used for guarded writes. A forced refresh
    /// admits only the exact source and revisions the caller edited.
    /// The returned job has the same lifecycle as text.refresh.
    ///
    /// ```
    /// use reovim_text_api::recovery;
    /// assert_eq!(recovery::decl().method(0).unwrap().name, "changed");
    /// ```
    api recovery ver 1 {
        0 changed() -> bool: READ;
        1 reload(guard: Guard) -> Rd: WRITE;
        2 restore(request: Restore) -> (): WRITE;
    }
    record Guard { source: Rd, head: u64, published: u64 }
    record Restore { guard: Guard, target: u64 }
}
