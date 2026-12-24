//! Where an undo and a redo leave the cursor, as Neovim 0.13.0 does with
//! keys that are typed. `|` ends a line.
mod common;

use common::host::{Host, check};
use common::on;
use reovim_plugin_vim::notation::keys;

#[test]
fn an_undo_goes_back_to_where_a_selection_was_started() {
    check(
        "aB cd ef|  gh ab|ij kl m||op",
        &[
            ("wveyGgvdu", "aB cd ef|  gh ab|ij kl m||op", (4, 1), "cd"),
            ("wveyjjgvdu", "aB cd ef|  gh ab|ij kl m||op", (2, 3), "cd"),
            ("wveyjjjgvdu", "aB cd ef|  gh ab|ij kl m||op", (3, 0), "cd"),
            ("wveyGgvdu<C-r>", "aB  ef|  gh ab|ij kl m||op", (0, 1), "cd"),
            ("wveyGgvUu", "aB cd ef|  gh ab|ij kl m||op", (4, 1), "cd"),
            ("wveyGgvrxu", "aB cd ef|  gh ab|ij kl m||op", (4, 1), "cd"),
            ("Gvyggwgvdu", "aB cd ef|  gh ab|ij kl m||op", (0, 3), "o"),
            ("wvjyGgvdu", "aB cd ef|  gh ab|ij kl m||op", (4, 1), "cd ef|  gh"),
            ("wVyjjgvdu", "aB cd ef|  gh ab|ij kl m||op", (2, 0), "aB cd ef"),
            ("GVyggwgvdu", "aB cd ef|  gh ab|ij kl m||op", (0, 3), "op"),
        ],
    );
    check(
        "ab cdef|cd efgh|kl mnop",
        &[
            ("j<C-v>lcQR<Esc>", "ab cdef|QR efgh|kl mnop", (1, 1), "cd"),
            ("j<C-v>lcQR<Esc>j0.", "ab cdef|QR efgh|QR mnop", (2, 1), "kl"),
            ("j<C-v>lcQR<Esc>0.", "ab cdef|QR efgh|kl mnop", (1, 1), "QR"),
            ("jvlcQR<Esc>0.u", "ab cdef|QR efgh|kl mnop", (1, 0), "QR"),
            ("jcwQR<Esc>0.u", "ab cdef|QR efgh|kl mnop", (1, 0), "QR"),
            (
                "j<C-v>lcQR<Esc>0<C-v>lcQR<Esc>",
                "ab cdef|QR efgh|kl mnop",
                (1, 1),
                "QR",
            ),
        ],
    );
}

#[test]
fn an_undo_of_a_line_typed_goes_back_to_the_cursor() {
    check(
        "ab cd|ef gh|ij kl|mn op",
        &[
            ("jl:3d<CR>u", "ab cd|ef gh|ij kl|mn op", (1, 1), "ij kl"),
            ("jl:1d<CR>u", "ab cd|ef gh|ij kl|mn op", (1, 1), "ab cd"),
            ("G:1,2d<CR>u", "ab cd|ef gh|ij kl|mn op", (3, 0), "ab cd|ef gh"),
            ("jlVj:d<CR>u", "ab cd|ef gh|ij kl|mn op", (1, 1), "ef gh|ij kl"),
            ("G2lVkh:d<CR>u", "ab cd|ef gh|ij kl|mn op", (3, 2), "ij kl|mn op"),
            (
                "G2l<C-v>kh:d<CR>u",
                "ab cd|ef gh|ij kl|mn op",
                (3, 2),
                "ij kl|mn op",
            ),
            ("jlVj:<Esc>l:d<CR>u", "ab cd|ef gh|ij kl|mn op", (1, 1), "ef gh"),
        ],
    );
}

#[test]
fn an_undo_of_a_change_by_line_goes_back_to_the_cursor() {
    check(
        "alpha|beta|gamma|delta|epsilon",
        &[
            ("jl:1s/a/Q/<CR>u", "alpha|beta|gamma|delta|epsilon", (1, 1), ""),
            ("jl:2s/e/Q/<CR>u", "alpha|beta|gamma|delta|epsilon", (1, 1), ""),
            ("jl:4,5s/a/Q/<CR>u", "alpha|beta|gamma|delta|epsilon", (1, 1), ""),
            ("jl:%s/a/Q/g<CR>u", "alpha|beta|gamma|delta|epsilon", (1, 1), ""),
            (
                "jl:g/a/s/a/Q/<CR>u",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:g/a/d<CR>u",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "delta",
            ),
            (
                "G2l:g/m/d<CR>u",
                "alpha|beta|gamma|delta|epsilon",
                (4, 2),
                "gamma",
            ),
            ("G2l:1s/a/Q/<CR>u", "alpha|beta|gamma|delta|epsilon", (4, 2), ""),
            (
                "G2l:g/a/s/a/Q/<CR>u",
                "alpha|beta|gamma|delta|epsilon",
                (4, 2),
                "",
            ),
            ("jlVj:s/a/Q/<CR>u", "alpha|beta|gamma|delta|epsilon", (1, 1), ""),
            ("3lVjj:s/a/Q/<CR>u", "alpha|beta|gamma|delta|epsilon", (0, 3), ""),
            (
                "G2lVkk:g/a/s/a/Q/<CR>u",
                "alpha|beta|gamma|delta|epsilon",
                (4, 2),
                "",
            ),
            ("j$:%s/a/Q/<CR>uk", "alpha|beta|gamma|delta|epsilon", (0, 3), ""),
            ("jl:3s/a/Q/<CR>uj", "alpha|beta|gamma|delta|epsilon", (2, 1), ""),
            ("j$:d<CR>uj", "alpha|beta|gamma|delta|epsilon", (2, 3), "beta"),
        ],
    );
}

#[test]
fn a_redo_of_a_line_typed_goes_back_when_it_is_beside() {
    check(
        "alpha|beta|gamma|delta|epsilon",
        &[
            (
                "jl:3,4s/a/Q/<CR>u<C-r>",
                "alpha|beta|gQmma|deltQ|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:3,4s/a/Q/<CR>u3G$<C-r>",
                "alpha|beta|gQmma|deltQ|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:3,4s/a/Q/<CR>u<C-r>u",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:%s/a/Q/<CR>u<C-r>",
                "Qlpha|betQ|gQmma|deltQ|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:4s/a/Q/<CR>u<C-r>",
                "alpha|beta|gamma|deltQ|epsilon",
                (3, 1),
                "",
            ),
            (
                "jl:4s/a/Q/<CR>u<C-r>u",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "",
            ),
            ("jl:4d<CR>u3G$<C-r>", "alpha|beta|gamma|epsilon", (3, 6), "delta"),
            (
                "jl:g/m/s/m/Q/<CR>u<C-r>",
                "alpha|beta|gaQma|delta|epsilon",
                (1, 1),
                "",
            ),
            ("jl:g/m/d<CR>u<C-r>", "alpha|beta|delta|epsilon", (1, 1), "gamma"),
            ("jl:g/a/d<CR>u<C-r>", "epsilon", (0, 1), "delta"),
            (
                "G2lVkk:s/a/Q/<CR>u<C-r>",
                "alpha|beta|gQmma|deltQ|epsilon",
                (4, 2),
                "",
            ),
            ("jl:d<CR>u3G$<C-r>", "alpha|gamma|delta|epsilon", (1, 1), "beta"),
        ],
    );
}

#[test]
fn two_lines_typed_are_undone_each_to_its_cursor() {
    check(
        "alpha|beta|gamma|delta|epsilon",
        &[
            (
                "jl:3s/a/Q/<CR>:4s/a/Q/<CR>u",
                "alpha|beta|gQmma|delta|epsilon",
                (2, 0),
                "",
            ),
            (
                "jl:3s/a/Q/<CR>:4s/a/Q/<CR>uu",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:3s/a/Q/<CR>:4s/a/Q/<CR>uu<C-r>",
                "alpha|beta|gQmma|delta|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:3s/a/Q/<CR>:4s/a/Q/<CR>uu<C-r><C-r>",
                "alpha|beta|gQmma|deltQ|epsilon",
                (2, 0),
                "",
            ),
            (
                "jl:4s/a/Q/<CR>:1s/a/Q/<CR>u",
                "alpha|beta|gamma|deltQ|epsilon",
                (3, 0),
                "",
            ),
            (
                "jl:4s/a/Q/<CR>:1s/a/Q/<CR>uu",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:%s/a/Q/<CR>:%s/a/Q/<CR>u",
                "Qlpha|betQ|gQmma|deltQ|epsilon",
                (3, 0),
                "",
            ),
            (
                "jl:%s/a/Q/<CR>:%s/a/Q/<CR>uu",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "",
            ),
            (
                "jl:g/m/d<CR>:1s/a/Q/<CR>u",
                "alpha|beta|delta|epsilon",
                (2, 0),
                "gamma",
            ),
            (
                "jl:4s/a/Q/<CR>ggxu",
                "alpha|beta|gamma|deltQ|epsilon",
                (0, 0),
                "a",
            ),
            (
                "jl:4s/a/Q/<CR>ggxuu",
                "alpha|beta|gamma|delta|epsilon",
                (1, 1),
                "a",
            ),
        ],
    );
}

#[test]
fn a_redo_goes_back_to_a_cursor_in_its_lines() {
    check(
        "alpha|beta|gamma|delta|epsilon",
        &[
            ("3GlgUipu<C-r>", "ALPHA|BETA|GAMMA|DELTA|EPSILON", (2, 1), ""),
            ("2GlgUku3G$<C-r>", "ALPHA|BETA|gamma|delta|epsilon", (1, 1), ""),
            (
                "2Glofoo<Esc>u3G$<C-r>",
                "alpha|beta|foo|gamma|delta|epsilon",
                (1, 1),
                "",
            ),
            (
                "3Glyypu<C-r>",
                "alpha|beta|gamma|gamma|delta|epsilon",
                (2, 1),
                "gamma",
            ),
            ("3Gldku<C-r>", "alpha|delta|epsilon", (1, 1), "beta|gamma"),
            ("3GlVkUu<C-r>", "alpha|BETA|GAMMA|delta|epsilon", (2, 1), ""),
        ],
    );
}

/// Deletes that find nothing where there is no text at all.
const EMPTY: [&str; 13] = [
    "x", "X", "D", "dh", "dl", "d0", "d^", "d$", "dw", "de", "db", "diw", "vd",
];

fn played(text: &str, typed: &str) -> Host {
    let mut host = Host::new(text);
    for key in keys(typed).unwrap() {
        host.typed(key);
    }
    host
}

#[test]
fn a_delete_in_an_empty_file_writes_no_line() {
    for delete in EMPTY {
        let host = played("", delete);
        let got = (host.vim.text(), host.changes(), host.vim.position());
        assert_eq!(got, ("", 0, (0, 0)), "{delete}");
        assert_eq!(host.vim.stored('"'), "", "{delete}");
    }
}

#[test]
fn a_delete_after_the_last_line_is_gone_is_no_change() {
    for delete in EMPTY {
        let before = played("abc\nde\n", "ggdG");
        let host = played("abc\nde\n", &format!("ggdG{delete}"));
        assert_eq!(host.vim.text(), before.vim.text(), "{delete}");
        assert_eq!(host.changes(), 1, "{delete}");
        assert_eq!(host.vim.stored('"'), "abc\nde\n", "{delete}");
        let host = played("abc\nde\n", &format!("ggdG{delete}u"));
        assert_eq!(host.vim.text(), "abc\nde\n", "{delete}");
    }
}

/// Lines below the selection's that another client changed are not the
/// ones an undo goes back to its start for.
#[test]
fn an_undo_of_a_change_below_does_not_go_to_the_selection() {
    let mut vim = on("a\nb\nc\nd\ne\n");
    common::typed(&mut vim, "jVU");
    let mine = vim.text().to_string();
    vim.loaded(mine.replace('e', "E").as_bytes());
    vim.changed_elsewhere();
    common::typed(&mut vim, "u");
    vim.loaded(mine.as_bytes());
    assert_eq!(vim.position(), (4, 0));
}
