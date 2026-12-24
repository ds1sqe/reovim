//! What a draft takes, sends and gives back.

use reovim_sdk::declare;

declare! {
    /// `/self/dev/buffers/N`: the draft's own api, beside the `text`,
    /// `history` and `publish` editable Buffers offer. Read-only
    /// presentations retain a READ source handle and have no History.
    /// They reject edits and publication with `Denied`; sync/reload
    /// and content generation remain available.
    ///
    /// A `replace` on a draft joins the pending revision and `sync` is
    /// what makes it a state on the server. A caller that wants a
    /// revision boundary asks for one. Once a flush, Undo or Redo finds
    /// that another Client's run landed first, the draft is stale: these,
    /// save and further edits return `Stale` without a wire call and
    /// keep the accepted text until `reload` takes the server's head.
    ///
    /// Capacity flushes are undo boundaries today. `reserve` validates
    /// 1..=256 edits, returning `Invalid` outside that bound and `Stale`
    /// for a stale draft. It flushes the prior pending revision only
    /// when that many edits would not fit. This capacity checkpoint is
    /// no lease; unrelated edits may consume room.
    /// `replace_pending` fences the visible generation before editing.
    /// An edit wholly inside the last pending insertion, including an
    /// append at its end, composes into that insertion before the capacity
    /// check. Other spans use normal pending edit behavior. This keeps a
    /// delayed pair suffix in its insertion's undo step without amending
    /// committed History. Compacted text remains limited to 1 MiB;
    /// exhaustion returns `NoSpace` before changing content. Compacted
    /// spans require UTF-8 boundaries (`Invalid`); a generation mismatch
    /// returns `Stale`.
    /// Deferred writes retain at most 16 frozen batches per draft. While
    /// that queue is full, further edits stay local against one anchor;
    /// `sync` may report `NoSpace` without losing accepted input. Overflow
    /// composes across turns into one undo step when a provider transaction
    /// fits. Large raw changes use consecutive 64 KiB transactions and
    /// report their undo-step count on completion.
    /// `generation` counts atomic visible content changes, including
    /// pending edits, undo, redo and reload. Reads preserve it; sync
    /// preserves it unless canonical content differs from the draft.
    /// It is Buffer-owned and independent of syntax view generations.
    /// Capture it before and after reading source to reject stale text;
    /// fence close/reopen additionally by the resolved draft rd.
    /// `status` reads local state without polling. A completed split raw
    /// batch, or a step over dropped states, leaves its generation in `notice`
    /// and a `message`; a consumer presents each (handle, notice) once.
    /// `held` means an explicit History command, from any caller, owns
    /// the draft model. Consumers retain input until that command releases it.
    /// `cancel` preserves accepted local bytes: sent work may still commit
    /// and stays uncertain until owner readback reconciles it.
    /// Explicit source refresh and its leased status are owned by
    /// `clients/core/api/refresh.md`; it never flushes pending edits.
    /// `adopt` is `reload` for a draft without edits of its own: what is
    /// unsaved in it is then another Client's. `whose` tells for text
    /// `history.current` calls unsaved who made it, this draft, another
    /// Client or both.
    /// Edits the Server has no room for stay pending; `step` takes the
    /// last back or on again, `false` with none. `source_edits` is what
    /// a view's pending edits change in its source, at the revision they
    /// stand on, the same length and in order. Version 7 adds both.
    /// `leave` asks the Server whether this Client may go with `own`
    /// handles on the Buffer, as `reovim_text_api::leave` does. Version 8
    /// adds it.
    /// Callers rebuild.
    ///
    /// ```no_run
    /// use reovim_client_api::draft;
    /// use reovim_kernel_interface::{Calls, Error, Handle};
    /// fn append(mut ctx: &dyn Calls, h: Handle, at: u64)
    ///     -> Result<(), Error>
    /// {
    ///     let mut call = draft::Call(&mut ctx, h);
    ///     let generation = call.generation()?;
    ///     call.replace_pending(draft::PendingEdit {
    ///         expected_generation: generation,
    ///         at, len: 0, text: ")".into(),
    ///     })
    /// }
    /// ```
    api draft ver 8 {
        0 sync() -> (): WRITE;
        1 reload() -> (): WRITE;
        2 reserve(edits: u32) -> (): WRITE;
        3 generation() -> u64: READ;
        4 refresh(expected: u64) -> Rd: WRITE;
        5 replace_pending(change: PendingEdit) -> (): WRITE;
        6 status() -> Status: READ;
        7 cancel() -> (): WRITE;
        8 adopt() -> (): WRITE;
        9 whose() -> Whose: READ;
        10 step(back: bool) -> bool: WRITE;
        11 source_edits() -> SourceEdits: READ;
        12 leave(own: u32) -> bool: WRITE;
    }
    record Refresh {
        done: bool, error: utf8(16), generation: u64, external: bool
    }
    record Whose { mine: bool, theirs: bool }
    record PendingEdit {
        expected_generation: u64, at: u64, len: u64, text: utf8(1 << 20)
    }
    record Status {
        pending: bool, uncertain: bool, error: utf8(16),
        notice: u64, message: utf8(96), held: bool
    }
    record SourceEdits { revision: u64, edits: [SourceEdit; 256] }
    record SourceEdit { at: u64, bytes: [u8; 65536] }
}
