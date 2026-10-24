//! Contracts shared by chrome Plugins and their Client host.
//!
//! The Client provides region bindings and facts. See the contract
//! in `clients/core/api/chrome.md` for ownership and presentation.
//!
//! ```
//! use reovim_client_api::{NONE, chrome::regions::Context};
//! let context = Context {
//!     mode: NONE, pending: NONE, recording: NONE, search: NONE,
//! };
//! assert_eq!(context.search, NONE);
//! ```

use reovim_sdk::declare;

declare! {
    use crate::resolver::Input;
    /// `/self/dev/regions`: attach a chrome Plugin's View to a region.
    ///
    /// `attach` returns the region rd, with `ask`, `size`, `view`
    /// and `input/keyboard` children bound by the host. `view` serves
    /// `window::View` bytes.
    /// `role` is `bufferline`, `statusline`, `minibuffer` or
    /// `notification`; other roles are Invalid. An attachment belongs
    /// to its View's Plugin and ends when that Plugin is unloaded.
    /// Reattaching the same View updates its role without another region.
    /// A conflicting attachment for an occupied role is Busy.
    ///
    /// The host owns focus. `focus(view)` requests keyboard focus for
    /// an attached minibuffer; NONE restores its originating window.
    /// Other Views are Invalid. Focus never changes that window's identity.
    /// The main host records inputs before `route`; a focused minibuffer's
    /// View receives each complete Input through resolver::resolve and
    /// returns Nothing. With no focused minibuffer, route returns false.
    /// The tui allocates rows and clips; a Plugin specifies no coordinates.
    ///
    /// Each editing window's `context` is a READ cell of `Context`:
    /// source Rds, NONE when absent. Mode is UTF-8 text; pending is
    /// showcmd text; recording is register text or empty; search is
    /// an encoded Rd of a search being filled, or NONE. Completion,
    /// cancellation or replacement clears that source. Changes to a
    /// source or its binding emit Modify on that source or context.
    ///
    /// ```ignore
    /// use client.regions
    /// regions.attach (regions.at /self/dev/regions)
    ///     "statusline" /self/statusline/view
    /// ```
    api regions ver 1 {
        0 attach(args: Attachment) -> Rd: WRITE;
        1 focus(view: Rd) -> (): WRITE;
        2 route(input: Input) -> bool: WRITE;
    }
    record Attachment { role: utf8(16), view: Rd }
    record Context { mode: Rd, pending: Rd, recording: Rd, search: Rd }
}

declare! {
    /// `/self/minibuffer/line`: the shared shell line in its own region.
    ///
    /// `owner` offers the `prompt` api and retains the operation,
    /// count, return mode and preview origin. `prompt` is display text
    /// such as `:`, `/` or `?`; `history` names the owner's history
    /// namespace and `text` is the initial editable line.
    /// The minibuffer holds sh::Line, history and completion, requests
    /// focus while open, and returns focus on submit or cancellation.
    /// A second open while one is active is Busy. Invalid owners and
    /// invalid text are refused before changing the active session.
    /// Owner removal cancels the session and restores window focus.
    ///
    /// ```ignore
    /// use client.minibuffer
    /// minibuffer.open (minibuffer.at /self/minibuffer/line)
    ///     /self/editor/prompt ":" "command" ""
    /// ```
    api minibuffer ver 1 {
        0 open(args: Open) -> (): WRITE;
    }
    record Open {
        owner: Rd, prompt: utf8(64), history: utf8(64), text: utf8(4096)
    }
}

declare! {
    /// The originating host's minibuffer callbacks, on `Open.owner`.
    ///
    /// `changed` supplies the complete edited line for preview;
    /// `submit` supplies it once to commit; `cancel` restores the
    /// saved origin. The minibuffer releases its mutable state before
    /// calling the owner. The owner uses the existing Command/shell
    /// and search::seek doors; no resolver state crosses this api.
    /// A rejected change leaves the session open. Submit and cancel
    /// end it, including when the callback fails; failures are reported.
    /// Empty lines are valid. Calls without an active session are Invalid.
    /// `complete` returns normalized `text`, then candidates replacing
    /// the token from byte `from` in that text,
    /// as sh::Completion does; `form` is one candidate's usage or empty.
    /// The owner supplies style-specific choices and existing shell
    /// completion; the minibuffer owns menu selection and line history.
    /// PATH/cwd come from the owner's existing env, not another Open field.
    ///
    /// ```ignore
    /// use client.prompt
    /// prompt.changed (prompt.at /self/editor/prompt) "needle"
    /// ```
    api prompt ver 1 {
        0 changed(text: utf8(4096)) -> (): WRITE;
        1 submit(text: utf8(4096)) -> (): WRITE;
        2 cancel() -> (): WRITE;
        3 complete(text: utf8(4096)) -> Completion: READ;
    }
    record Completion {
        text: utf8(4096), from: u64,
        candidates: [utf8(4096); 1024], form: utf8(4096)
    }
}

declare! {
    #[allow(unused_imports, unused_variables)]
    /// `/self/<plugin>/messages`: a sequence-addressed READ stream.
    ///
    /// A read at a sequence returns complete encoded Message records
    /// from there, concatenated without a collection prefix; an empty
    /// read means caught up. Each append emits Modify. Sequences only
    /// increase; a bounded source drops its oldest entries, and a
    /// reader detects a gap when the first retained seq exceeds its
    /// cursor, as with /sys/log. A read too small for the next whole
    /// record is Invalid and consumes nothing.
    /// `level` uses sdk::log::LEVELS (0 through 7); `text` is UTF-8.
    /// Info identifies the source; no Plugin name is copied into messages.
    ///
    /// ```
    /// use reovim_client_api::chrome::messages::Message;
    /// let warning = Message { seq: 1, level: 4, text: "missing".into() };
    /// assert_eq!(warning.level, 4);
    /// ```
    api messages ver 1 {}
    record Message { seq: u64, level: u8, text: utf8(4096) }
}

declare! {
    /// The attached notification View offers its next visibility deadline.
    /// Host monotonic nanoseconds, read through `/self/dev/clock`, are
    /// independent of Kernel log timestamps. Zero means no expiry.
    /// The drawer caches this deadline and reads the View once when due;
    /// that expiry read performs no source reads or wire operations.
    ///
    /// ```
    /// assert_eq!(
    ///     reovim_client_api::chrome::notification::decl().api,
    ///     "notification",
    /// );
    /// ```
    api notification ver 1 {
        0 deadline() -> u64: READ;
    }
}
