//! Macros and long commands, cut where a slice of a frame ends.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::one;
use reovim_client::dev::Clip;
use reovim_client::{Host, Rvm, bin};
use reovim_module_search::Search;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};

thread_local! { static LOOKS: Cell<u64> = const { Cell::new(0) }; }

/// A clock on which each look takes a nanosecond, so that the length of a
/// slice says after how many looks it ends.
fn counted() -> u64 {
    LOOKS.set(LOOKS.get() + 1);
    LOOKS.get()
}

/// The editor after `typing` in `text`, with slices of `nanos`. Tests run
/// side by side, so each has a `name`.
fn after(name: &str, text: &str, typing: &str, nanos: u64) -> Rc<Editor> {
    let rig = Rig::new(name);
    rig.file("note", text.as_bytes());
    let host = Rc::new(Host::over(rig.client(), counted));
    bin::boot(&host, Rvm::none()).unwrap();
    let fipe = reovim_plugin_fipe::boot();
    let term = reovim_sdk::env::surface();
    host.load("term", term.module, term.drivers).unwrap();
    host.load("fipe", fipe.module, fipe.drivers).unwrap();
    let search = Rc::new(Search::new());
    host.load("search", search.clone(), vec![search]).unwrap();
    let vim = Editor::new();
    vim.slice_after(nanos);
    let table = one(vim.clone());
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, typing);
    let mut frames = 0;
    while vim.waiting() {
        tui.tick().unwrap();
        frames += 1;
        assert!(frames < 2000, "{typing} never ends in slices of {nanos}");
    }
    tui.tick().unwrap();
    vim
}

/// A macro searches, changes how long the text is and searches again. The
/// last search finds what Neovim's does, however few keys a frame ran, or
/// when it ran them all: the list of the first search is of another text.
#[test]
fn a_search_after_a_change_in_one_macro_lands_as_nvims_does() {
    for (typing, to) in [
        (r"Gob<CR>b<CR>zz b<Esc>/b<CR>", (0, 0)),
        (r"Gob<CR>b<CR>zz b<Esc>?b<CR>", (10, 0)),
        (r"Gob<CR>b<CR>zz b<Esc>n", (10, 0)),
        (r"Gob<CR>b<CR>zz b<Esc>N", (0, 0)),
        (r"Gob<CR>b<CR>zz b<Esc>3n", (8, 3)),
        (r"Gob<CR>b<CR>zz b<Esc>2/b<CR>", (1, 0)),
        (r"Gob<CR>b<CR>zz b<Esc>*", (0, 0)),
        (r"Gob<CR>b<CR>zz b<Esc>3#", (8, 3)),
        (r":g/b/s/$/\rb/<CR>/b<CR>", (0, 0)),
        (r":g/b/s/$/\rb/<CR>?b<CR>", (22, 0)),
        (r"Gdk/b<CR>", (0, 0)),
        (r"dd?b<CR>", (1, 0)),
    ] {
        let typing = format!("qb?b<CR>{typing}q@b");
        for nanos in [0, u64::MAX] {
            let vim =
                after("limits-search", "b\nb\nb\nb\nb\nb\n", &typing, nanos);
            assert_eq!(vim.position(), to, "{typing} in slices of {nanos}");
        }
    }
}

/// What the lines of a `:g` show waits for the last of them. A listing
/// opened after an earlier one would take the place of the text they are
/// in, and the lines left would not run.
#[test]
fn a_global_shows_its_listing_after_its_last_line() {
    for nanos in 0..48 {
        let vim = after(
            "limits-listing",
            "a\nb\nc\nd\ne\nf\n",
            ":v/^b/jumps<CR>",
            nanos,
        );
        let listing = vim.text();
        assert!(listing.contains("/note:6\tf"), "{nanos}: {listing}");
    }
}
