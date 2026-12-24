//! Normal mode's keys in a selection, and `<BS>`, as Neovim 0.13.0 has
//! them. `|` ends a line.
mod common;

use common::Vim;
use common::host::Host;
use reovim_client_api::origin;
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::{Effect, Mode, notation};

const TEXT: &str = "one two|  three four|five six||seven eight|nine ten";

const INSERTS: &[Row] = &[
    (
        "jllvjlIX<Esc>",
        "one two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "jllvjlAX<Esc>",
        "one two|  three four|fiveX six||seven eight|nine ten",
        (2, 4),
    ),
    (
        "jllVjlIX<Esc>",
        "one two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "jllVjlAX<Esc>",
        "one two|  three four|fiveX six||seven eight|nine ten",
        (2, 4),
    ),
    (
        "jllvkIX<Esc>",
        "onXe two|  three four|five six||seven eight|nine ten",
        (0, 2),
    ),
    (
        "jllvkAX<Esc>",
        "one two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "jllVkIX<Esc>",
        "onXe two|  three four|five six||seven eight|nine ten",
        (0, 2),
    ),
    (
        "jllVkAX<Esc>",
        "one two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "vwoIX<Esc>",
        "Xone two|  three four|five six||seven eight|nine ten",
        (0, 0),
    ),
    (
        "vwoAX<Esc>",
        "Xone two|  three four|five six||seven eight|nine ten",
        (0, 0),
    ),
    (
        "wvlAX<Esc>",
        "one twXo|  three four|five six||seven eight|nine ten",
        (0, 6),
    ),
    (
        "$v0AX<Esc>",
        "Xone two|  three four|five six||seven eight|nine ten",
        (0, 0),
    ),
    (
        "v$AX<Esc>",
        "one twXo|  three four|five six||seven eight|nine ten",
        (0, 6),
    ),
    (
        "$VAX<Esc>",
        "one twXo|  three four|five six||seven eight|nine ten",
        (0, 6),
    ),
    (
        "v$jjAX<Esc>",
        "one two|  three four|five siXx||seven eight|nine ten",
        (2, 7),
    ),
    (
        "j$vkIX<Esc>",
        "one twoX|  three four|five six||seven eight|nine ten",
        (0, 7),
    ),
    (
        "jjjlllvjIX<Esc>",
        "one two|  three four|five six|X|seven eight|nine ten",
        (3, 0),
    ),
    (
        "lvjjjAX<Esc>",
        "one two|  three four|five six|X|seven eight|nine ten",
        (3, 0),
    ),
    (
        "jllvjl2IX<Esc>",
        "one two|XX  three four|five six||seven eight|nine ten",
        (1, 1),
    ),
    (
        "jllvjl2AX<Esc>",
        "one two|  three four|fiveXX six||seven eight|nine ten",
        (2, 5),
    ),
    (
        "jllvjlI<Esc>",
        "one two|  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "jllvjlA<Esc>",
        "one two|  three four|five six||seven eight|nine ten",
        (2, 3),
    ),
    (
        "jllvjlIX<Esc>u",
        "one two|  three four|five six||seven eight|nine ten",
        (1, 2),
    ),
    (
        "wviwIX<Esc>u",
        "one two|  three four|five six||seven eight|nine ten",
        (0, 4),
    ),
    (
        "jllvjlIX<Esc>jj.",
        "one two|X  three four|five six|X|seven eight|nine ten",
        (3, 0),
    ),
    (
        "jllvjlAX<Esc>jj.",
        "one two|  three four|fiveX six||seven eight|nine tXen",
        (5, 6),
    ),
    (
        "wviwAa<Esc>w.",
        "one twoa|  threea four|five six||seven eight|nine ten",
        (1, 7),
    ),
    (
        "vlAa<Esc>jl.",
        "onae two|  thraee four|five six||seven eight|nine ten",
        (1, 5),
    ),
    (
        "VAa<Esc>1G3.",
        "aone two|  three four|afive six||seven eight|nine ten",
        (2, 0),
    ),
    (
        "v2IX<Esc>j.",
        "XXone two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "v2AX<Esc>j.",
        "XXone two|  Xthree four|five six||seven eight|nine ten",
        (1, 2),
    ),
    (
        "<C-v>j2IX<Esc>jj.",
        "XXone two|XX  three four|Xfive six|X|seven eight|nine ten",
        (2, 0),
    ),
    (
        "V2IX<Esc>j3.",
        "XXone two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "v2IX<Esc>j.j.",
        "XXone two|X  three four|Xfive six||seven eight|nine ten",
        (2, 0),
    ),
    (
        "wvl<Esc>gv2IX<Esc>j.",
        "XXone two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "wv<BS>IX<Esc>j.",
        "Xone two|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "wv<BS>AX<Esc>j.",
        "one Xtwo|  thrXee four|five six||seven eight|nine ten",
        (1, 5),
    ),
    (
        "wv<BS>AX<Esc>j0.",
        "one Xtwo|X  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "wvll<Esc>gvAX<Esc>j.",
        "one twoX|  three Xfour|five six||seven eight|nine ten",
        (1, 8),
    ),
    (
        "jwvj<Esc>gvAX<Esc>gg.",
        "one two|  thXree four|fivXe six||seven eight|nine ten",
        (1, 4),
    ),
    (
        "jwv2j<Esc>gvAX<Esc>gg.",
        "one two|  three four|Xfive six|X|seven eight|nine ten",
        (2, 0),
    ),
    (
        "jwvj<Esc>gvIX<Esc>gg.",
        "Xone two|X  three four|five six||seven eight|nine ten",
        (0, 0),
    ),
    (
        "jwVj<BS>AX<Esc>gg.",
        "one two|  tXhree four|fiXve six||seven eight|nine ten",
        (1, 3),
    ),
    (
        "jjv<BS>AX<Esc>",
        "one two|  three four|Xfive six||seven eight|nine ten",
        (2, 0),
    ),
    (
        "vAX<Esc>j$.",
        "Xone two|  three fouXr|five six||seven eight|nine ten",
        (1, 11),
    ),
    ("gtx3.", "two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("dgtw", "one two|  three four|five six||seven eight|nine ten", (0, 4)),
    (
        "wvj<Esc>gvIX<Esc>G.",
        "Xone two|  three four|five six||seven eight|Xnine ten",
        (5, 0),
    ),
    (
        "wvj<Esc>gvAX<Esc>G.",
        "one two|  thrXee four|five six||seven eight|nine tXen",
        (5, 6),
    ),
    (
        "wv2j<Esc>gvAX<Esc>5G$.",
        "one two|  three four|five Xsix||seven eight|nine tenX",
        (5, 8),
    ),
    (
        "jwvjj<BS>AX<Esc>gg.",
        "one two|  threeX four|five sixX||seven eight|nine ten",
        (1, 7),
    ),
    (
        "wv$<Esc>gvAX<Esc>j0.",
        "one twXo|  three fouXr|five six||seven eight|nine ten",
        (1, 11),
    ),
    ("wvllAX<Esc>j1vd", "one twoX|five six||seven eight|nine ten", (1, 7)),
    (
        "vlAa<Esc>j2.",
        "onae two|  three four|fivea six||seven eight|nine ten",
        (2, 4),
    ),
    (
        "wviwAa<Esc>j4.",
        "one twoa|  three four|five six||seven eighta|nine ten",
        (4, 11),
    ),
    (
        "wv<BS>AX<Esc>j2.",
        "one Xtwo|  three four|five six||seven eight|nine Xten",
        (5, 5),
    ),
    (
        "jvj0<BS>AX<Esc>",
        "one two|  three fourX|five six||seven eight|nine ten",
        (1, 12),
    ),
];

const PUTS: &[Row] = &[
    ("ywjllvjgp", "one two|  one e six||seven eight|nine ten", (1, 6)),
    ("ywjllvjgP", "one two|  one e six||seven eight|nine ten", (1, 6)),
    ("yyjllvjgp", "one two|  |one two|e six||seven eight|nine ten", (3, 0)),
    ("yyjllvjgP", "one two|  |one two|e six||seven eight|nine ten", (3, 0)),
    (
        "yyjllvj2gp",
        "one two|  |one two|one two|e six||seven eight|nine ten",
        (4, 0),
    ),
    (
        "yw<C-v>jyjjllvjgp",
        "one two|  three four|fioseven eight|ni ne ten",
        (3, 3),
    ),
    ("ywjllVjgp", "one two|one ||seven eight|nine ten", (2, 0)),
    ("ywjllVjgP", "one two|one ||seven eight|nine ten", (2, 0)),
    ("yyjllVjgp", "one two|one two||seven eight|nine ten", (2, 0)),
    ("yyjllVjgP", "one two|one two||seven eight|nine ten", (2, 0)),
    ("yyjllVj2gp", "one two|one two|one two||seven eight|nine ten", (3, 0)),
    (
        "yw<C-v>jyjjllVjgp",
        "one two|  three four|o| |seven eight|nine ten",
        (4, 0),
    ),
    (
        "ywjll<C-v>jgp",
        "one two|  one hree four|fione e six||seven eight|nine ten",
        (1, 6),
    ),
    (
        "ywjll<C-v>jgP",
        "one two|  one hree four|fione e six||seven eight|nine ten",
        (1, 6),
    ),
    (
        "yyjll<C-v>jgp",
        "one two|  hree four|fie six|one two||seven eight|nine ten",
        (4, 0),
    ),
    (
        "yyjll<C-v>jgP",
        "one two|one two|  hree four|fie six||seven eight|nine ten",
        (2, 0),
    ),
    (
        "yyjll<C-v>j2gp",
        "one two|  hree four|fie six|one two|one two||\
                 seven eight|nine ten",
        (5, 0),
    ),
    (
        "yw<C-v>jyjjll<C-v>jgp",
        "one two|  three four|oe six| |seven eight|nine ten",
        (3, 0),
    ),
    ("Vggjgpx", "ive six||seven eight|nine ten", (0, 0)),
    ("wyiwvjgp.", "one twotwo|  thr||seven eight|nine ten", (1, 4)),
    ("yyVgp.", "one two|one two|five six||seven eight|nine ten", (2, 0)),
    (
        "yyjviwgp",
        "one two||one two|three four|five six||seven eight|nine ten",
        (3, 0),
    ),
    (
        "yyjviwgpu",
        "one two|  three four|five six||seven eight|nine ten",
        (1, 0),
    ),
    (
        "yiwwviwgpu",
        "one two|  three four|five six||seven eight|nine ten",
        (0, 4),
    ),
    (
        "yiwwviwgPp",
        "one onetwo|  three four|five six||seven eight|nine ten",
        (0, 9),
    ),
    (
        "yiwwviwgpp",
        "one onetwo|  three four|five six||seven eight|nine ten",
        (0, 9),
    ),
    ("yyGVgp", "one two|  three four|five six||seven eight|one two", (5, 0)),
    ("yyGVgP", "one two|  three four|five six||seven eight|one two", (5, 0)),
    ("yyGVkgpx", "one two|  three four|five six||ne two", (4, 0)),
    (
        "yiwjjjVgp",
        "one two|  three four|five six|one|seven eight|nine ten",
        (4, 0),
    ),
    (
        "yiwjjjvgp",
        "one two|  three four|five six|oneseven eight|nine ten",
        (3, 3),
    ),
    (
        "yiww$vgp",
        "one twone|  three four|five six||seven eight|nine ten",
        (0, 8),
    ),
    (
        "yiww$v$gp",
        "one twone  three four|five six||seven eight|nine ten",
        (0, 9),
    ),
    (
        "yyw$v$gp",
        "one tw|one two|  three four|five six||seven eight|nine ten",
        (2, 0),
    ),
    (
        "yiw<C-v>jgp",
        "onene two|one three four|five six||seven eight|nine ten",
        (0, 3),
    ),
    (
        "yiw<C-v>j2gpx",
        "oneonee two|oneone three four|five six||seven eight|nine ten",
        (0, 6),
    ),
    (
        "v$yjvgpx",
        "one two|one two|three four|five six||seven eight|nine ten",
        (2, 0),
    ),
    ("v$yjVgpx", "one two|one two||ive six||seven eight|nine ten", (3, 0)),
    (
        "v$yjv2gpx",
        "one two|one two|one two|three four|five six||seven eight|nine ten",
        (3, 0),
    ),
    (
        "jjVjyggVgpx",
        "five six|| three four|five six||seven eight|nine ten",
        (2, 0),
    ),
    ("vgPP", "one two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("vgpp", "noe two|  three four|five six||seven eight|nine ten", (0, 1)),
    ("vgpP", "one two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("vjgpP", "one two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("w<C-v>jgpx", "one o|  thee four|five six||seven eight|nine ten", (0, 4)),
    ("\"_vgpx", "e two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("V\"_gpx", "| three four|five six||seven eight|nine ten", (1, 0)),
    ("V\"_px", "|  three four|five six||seven eight|nine ten", (0, 0)),
    ("VgPp", "  three four|one two|five six||seven eight|nine ten", (1, 0)),
    ("Vgpp", "  three four|one two|five six||seven eight|nine ten", (1, 0)),
    ("VgPP", "one two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("\"aVgPp", "  three four|one two|five six||seven eight|nine ten", (1, 0)),
    ("VjgPp", "five six|one two|  three four||seven eight|nine ten", (1, 0)),
    ("y$VGgpx", "one tw", (0, 5)),
    ("yjVGgpkx", "one tw|  three four", (0, 5)),
    ("y$VG2gp", "one two|one two", (1, 6)),
    (
        "y$jjjjjVgpx",
        "one two|  three four|five six||seven eight|ne two",
        (5, 0),
    ),
    (
        "yyG<C-v>gpx",
        "one two|  three four|five six||seven eight|ine ten|ne two",
        (6, 0),
    ),
];

const BACK: &[Row] = &[
    ("jll3<BS>", "one two|  three four|five six||seven eight|nine ten", (0, 6)),
    ("jll9<BS>", "one two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("jj<BS>", "one two|  three four|five six||seven eight|nine ten", (1, 11)),
    ("j<BS>j", "one two|  three four|five six||seven eight|nine ten", (1, 6)),
    ("$j<BS>j", "one two|  three four|five six||seven eight|nine ten", (2, 7)),
    ("<BS>x", "ne two|  three four|five six||seven eight|nine ten", (0, 0)),
    (
        "qa<BS>xqj@a",
        "ne tw|  three four|five six||seven eight|nine ten",
        (0, 4),
    ),
    (
        "jjj<BS>i-<Esc>",
        "one two|  three four|five si-x||seven eight|nine ten",
        (2, 7),
    ),
    (
        "jjjv<BS><BS>d",
        "one two|  three four|five siseven eight|nine ten",
        (2, 7),
    ),
    ("jv<BS>d", "one two three four|five six||seven eight|nine ten", (0, 7)),
    ("jV<BS>d", "five six||seven eight|nine ten", (0, 7)),
    ("j<C-v><BS>d", "|four|five six||seven eight|nine ten", (0, 0)),
    ("jd<BS>", "one two  three four|five six||seven eight|nine ten", (0, 7)),
    ("jlld5<BS>", "one tthree four|five six||seven eight|nine ten", (0, 5)),
    ("jjd2<BS>", "one two|  three foufive six||seven eight|nine ten", (1, 11)),
    ("jjd<BS>", "one two|  three fourfive six||seven eight|nine ten", (1, 12)),
    ("jld<BS>.", "one two three four|five six||seven eight|nine ten", (0, 7)),
    ("jjjd<BS>", "one two|  three four|five six|seven eight|nine ten", (2, 7)),
    ("jjjjd<BS>", "one two|  three four|five six|seven eight|nine ten", (3, 0)),
    ("jjjjd2<BS>", "one two|  three four|five sixseven eight|nine ten", (2, 8)),
    ("jjjjjd3<BS>", "one two|  three four|five six||seven eignine ten", (4, 9)),
    ("d<BS>", "one two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("jd<BS>u", "one two|  three four|five six||seven eight|nine ten", (1, 0)),
    (
        "jllc<BS>X<Esc>",
        "one two| Xthree four|five six||seven eight|nine ten",
        (1, 1),
    ),
    (
        "jc<BS>X<Esc>",
        "one twoX  three four|five six||seven eight|nine ten",
        (0, 7),
    ),
    ("jlly<BS>", "one two|  three four|five six||seven eight|nine ten", (1, 1)),
    ("jy<BS>P", "one twoo|  three four|five six||seven eight|nine ten", (0, 6)),
    (
        "jjy<BS>p",
        "one two|  three fourr|five six||seven eight|nine ten",
        (1, 12),
    ),
    (
        "jjjjy3<BS>P",
        "one two|  three four|five six|ix||seven eight|nine ten",
        (2, 6),
    ),
    ("jgU<BS>", "one twO|  three four|five six||seven eight|nine ten", (0, 6)),
    ("jgu9<BS>", "one two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("j><BS>", "\tone two|  three four|five six||seven eight|nine ten", (0, 0)),
    ("wv<BS>d.", "one|  three four|five six||seven eight|nine ten", (0, 2)),
    ("jjV<BS>d.", "one two|nine ten", (1, 0)),
    (
        "jjV<BS>>.",
        "one two|\t\t  three four|\t\tfive six||seven eight|nine ten",
        (1, 1),
    ),
    ("w<C-v><BS>d.", "one|  three four|five six||seven eight|nine ten", (0, 2)),
    (
        "wv2<BS>gUj.",
        "onE Two|  THRee four|five six||seven eight|nine ten",
        (1, 2),
    ),
    (
        "wv<BS>cX<Esc>j.",
        "oneXwo|  tXee four|five six||seven eight|nine ten",
        (1, 3),
    ),
    ("wv<BS>hdj.", "onwo|  ee four|five six||seven eight|nine ten", (1, 2)),
    ("wvl<BS>dj.", "one wo|  thee four|five six||seven eight|nine ten", (1, 4)),
    ("wv<BS>iwd.", "  three four|five six||seven eight|nine ten", (0, 0)),
    (
        "wvl<Esc>gv<BS>d.",
        "one o|  three four|five six||seven eight|nine ten",
        (0, 4),
    ),
    (
        "wv<BS><Esc>vld.",
        "one|  three four|five six||seven eight|nine ten",
        (0, 2),
    ),
    (
        "yiwwv<BS>pj.",
        "oneonewo|  thre te four|five six||seven eight|nine ten",
        (1, 7),
    ),
    (
        "yiwwv<BS>gpj.",
        "oneonewo|  three t four|five six||seven eight|nine ten",
        (1, 9),
    ),
    (
        "yiwwv<BS>Pj.",
        "oneonewo|  throneee four|five six||seven eight|nine ten",
        (1, 7),
    ),
    (
        "wv<BS>r-j2.",
        "one--wo|  t---------|five six||seven eight|nine ten",
        (1, 3),
    ),
    (
        "jjjjc<BS>Q<Esc>",
        "one two|  three four|five six|Q|seven eight|nine ten",
        (3, 0),
    ),
    (
        "jjjjd<BS>p",
        "one two|  three four|five six|seven eight||nine ten",
        (4, 0),
    ),
    (
        "jjjjd2<BS>p",
        "one two|  three four|five sixs||even eight|nine ten",
        (2, 8),
    ),
    (
        "jjjjc2<BS>Q<Esc>",
        "one two|  three four|five sixQseven eight|nine ten",
        (2, 8),
    ),
    (
        "jjjjld2<BS>p",
        "one two|  three four|five six|e|sven eight|nine ten",
        (3, 0),
    ),
    (
        "jjjjy<BS>p",
        "one two|  three four|five six|||seven eight|nine ten",
        (4, 0),
    ),
    ("jjjjd<BS>.", "one two|  three four|five sixseven eight|nine ten", (2, 8)),
    ("v<BS>ldj.", "e two|three four|five six||seven eight|nine ten", (1, 0)),
    ("vjgg<BS>dj.", " three four|five six||seven eight|nine ten", (0, 0)),
    (
        "qqd<BS>jxqgg0@q",
        "one two|three four|five six||seven eight|nine ten",
        (1, 0),
    ),
];

/// The keys, the text they leave and the cursor's line and column.
type Row = (&'static str, &'static str, (usize, usize));

fn hosted(text: &str, keys: &str) -> Host {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 24, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    let mut host = Host::with(vim, text);
    for key in notation::keys(keys).unwrap() {
        host.typed(key);
    }
    host
}

fn check(mode: Mode, rows: &[Row]) {
    for &(keys, text, at) in rows {
        let vim = hosted(&TEXT.replace('|', "\n"), keys).vim;
        assert_eq!(vim.text().replace('\n', "|"), text, "{keys}");
        assert_eq!(vim.position(), at, "{keys}");
        assert_eq!(vim.mode(), mode, "{keys}");
    }
}

/// `I` and `A` are linewise in Neovim: the selection's first line is
/// taken from its start, but not the line the cursor is on above it.
#[test]
fn i_and_a_insert_beside_a_selection_of_text_or_lines() {
    check(Mode::Normal, INSERTS);
}

/// The cursor is behind chars, and on the line below lines. Both keep
/// what they replaced, which `P` alone does not.
#[test]
fn gp_and_upper_gp_over_a_selection_go_behind_the_put() {
    check(Mode::Normal, PUTS);
}

/// It is a motion in Normal mode, in a selection and for an operator.
#[test]
fn backspace_goes_left_over_a_lines_start() {
    check(Mode::Normal, BACK);
}

/// Whether `key` does something after `before`, from a place where every
/// motion has somewhere to go.
fn known(before: &str, key: &str) -> bool {
    let text = "{{{\n}}}\n{{{\n{{{\na (x) c d c d c d (x)\n}}}\n}}}\n\
                d {{{\n}}}\n\nb c";
    let ready = "v<Esc>ma/d<CR>5Gfdfdfcxu0fdfcfdG<C-o>";
    let mut vim = hosted(text, &format!("{ready}{before}")).vim;
    for key in notation::keys(key).unwrap() {
        let input = common::as_of(key, origin::TYPED);
        if let Effect::Tree(want) = vim.key(input) {
            vim.tree_found(want.epoch, None);
        }
    }
    !vim.rung()
}

/// A key that Normal mode has is refused in a selection only when it is
/// named here.
#[test]
fn a_selection_has_every_key_of_normal_mode_but_these() {
    let refused = [
        // Neovim refuses these too.
        ".", "<C-o>", "<C-r>", "<Tab>", "<C-^>", "ZQ", "ZZ",
        // They go to the window beside this one, which is not Neovim's.
        "<C-h>", "<C-k>", "<C-l>",
    ];
    let named = "<lt> <Space> <BS> <CR> <Tab> <Esc> <Left> <Right> <Up> \
                 <Down> <Home> <End> <C-^> <C-]>";
    let mut keys: Vec<_> = named.split(' ').map(String::from).collect();
    keys.extend(('!'..='~').filter(|c| *c != '<').map(String::from));
    keys.extend(('a'..='z').map(|c| format!("<C-{c}>")));
    for start in ["v", "V", "<C-v>"] {
        let mut lacking = Vec::new();
        for first in ["", "g", "z", "[", "]", "Z", "'", "`"] {
            let all = keys.iter().map(|key| format!("{first}{key}"));
            lacking.extend(all.filter(|k| known("", k) && !known(start, k)));
        }
        lacking.sort();
        let mut refused = refused.map(String::from);
        refused.sort();
        assert_eq!(lacking, refused, "{start}");
    }
    // The place is one where these work at all.
    for key in "n N ; , % * # u <C-r> <C-o> <Tab> zo zC zj zk [z ]z \
                ]h [h gt gd gF gp gv `a 'a h l j k <BS>"
        .split(' ')
    {
        assert!(known("", key), "{key}");
    }
    // An operator does not take these.
    assert!(!known("", "d]h") && !known("", "d[h"));
}

/// A count that makes too large a text puts nothing.
#[test]
fn a_put_over_a_selection_that_is_refused_moves_nothing() {
    let text = "ab\ncd\nef";
    for put in ["p", "gp", "gP"] {
        // One put before it, at another place.
        let keys = format!("Gylvpggyyjv9999999999{put}");
        let vim = hosted(text, &keys).vim;
        assert_eq!(vim.text(), text, "{put}");
        assert_eq!(vim.position(), (1, 0), "{put}");
    }
}

#[test]
fn a_refused_key_leaves_the_selection() {
    for key in ["<C-o>", "<Tab>", "<C-^>", "<C-r>", "ZZ", "ZQ", "jgF"] {
        for start in ["v", "V", "<C-v>"] {
            let vim = hosted("a b\nc", &format!("{start}{key}")).vim;
            assert!(matches!(vim.mode(), Mode::Visual(_)), "{start}{key}");
        }
    }
}
