//! Keys over a short text and what Neovim 0.13.0 leaves: the text, the
//! cursor and the unnamed register. `|` ends a line.
mod common;

use common::host::check;

#[test]
fn a_block_change_leaves_the_cursor_on_the_last_char_typed() {
    check(
        "aB cd ef|  gh ab|ij kl m|op",
        &[
            (
                "w<C-v>jcfoo<Esc>",
                "aB food ef|  gfoo ab|ij kl m|op",
                (0, 5),
                "c|h",
            ),
            ("w<C-v>jc<Esc>", "aB d ef|  g ab|ij kl m|op", (0, 2), "c|h"),
            ("w<C-v>jI<Esc>", "aB cd ef|  gh ab|ij kl m|op", (0, 2), ""),
            (
                "w<C-v>jcfoo<Esc>x",
                "aB fod ef|  gfoo ab|ij kl m|op",
                (0, 5),
                "o",
            ),
            (
                "w<C-v>jcfoo<Esc>j.",
                "aB food ef|  gfofoo ab|ij klfoom|op",
                (1, 7),
                "o| ",
            ),
            ("<C-v>jcab<Esc>", "abB cd ef|ab gh ab|ij kl m|op", (0, 1), "a| "),
            (
                "w<C-v>j$cfoo<Esc>",
                "aB foo|  gfoo|ij kl m|op",
                (0, 5),
                "cd ef|h ab",
            ),
            (
                "w<C-v>jCfoo<Esc>",
                "aB foo|  gfoo|ij kl m|op",
                (0, 5),
                "cd ef|h ab",
            ),
        ],
    );
}

#[test]
fn an_uppercase_name_adds_a_block_to_what_it_holds() {
    check(
        "aB cd ef|  gh ab|ij kl m|op",
        &[
            (
                "\"ayiw<C-v>jl\"Ay\"aP",
                "aBaB|  aB cd ef|  gh ab|ij kl m|op",
                (0, 0),
                "aBaB|  ",
            ),
            (
                "\"ayiwj<C-v>jl\"AyG\"ap",
                "aB cd ef|  gh ab|ij kl m|oaB  |ijp",
                (3, 1),
                "aB  |ij",
            ),
        ],
    );
}

#[test]
fn a_selection_shows_a_tab_from_its_first_cell() {
    check(
        "\tab|abcdefgh|xyz",
        &[
            ("2G05lv1G0jd", "\tab|gh|xyz", (1, 0), "abcdef"),
            ("2G05lvk0jd", "\tab|gh|xyz", (1, 0), "abcdef"),
            ("2G05l<C-v>1G0jd", "\tab|gh|xyz", (1, 0), "abcdef"),
            ("2G03lv1G0jy", "\tab|abcdefgh|xyz", (1, 0), "abcd"),
        ],
    );
    check(
        "a\tb|\tcd|abcdefghijkl|x\ty",
        &[
            ("2G0vlhjd", "a\tb|bcdefghijkl|x\ty", (1, 0), "\tcd|a"),
            ("jlvhjx", "a\tb|\tbcdefghijkl|x\ty", (1, 1), "cd|a"),
            ("G$vhkd", "a\tb|\tcd|a", (2, 0), "bcdefghijkl|x\ty"),
        ],
    );
}

#[test]
fn a_move_that_goes_nowhere_is_still_a_place() {
    check(
        "aB cd ef|  gh ab|ij kl m|op",
        &[
            ("gU0", "AB cd ef|  gh ab|ij kl m|op", (0, 0), ""),
            ("g~0", "AB cd ef|  gh ab|ij kl m|op", (0, 0), ""),
            ("gU0j.", "AB cd ef|  GH AB|ij kl m|op", (1, 0), ""),
            ("gUh", "AB cd ef|  gh ab|ij kl m|op", (0, 0), ""),
        ],
    );
    check(
        "aB cd ef|  gh ab|ij kl m||op",
        &[
            ("wxgg0d0j.", "aB d ef|  gh ab|ij kl m||op", (1, 0), "c"),
            ("wxgg0dhj.", "aB d ef|  gh ab|ij kl m||op", (1, 0), "c"),
            ("ywy0P", "aB cd ef|  gh ab|ij kl m||op", (0, 0), ""),
            ("c0x<Esc>", "xaB cd ef|  gh ab|ij kl m||op", (0, 0), ""),
            ("c<Home>x<Esc>", "xaB cd ef|  gh ab|ij kl m||op", (0, 0), ""),
            ("chx<Esc>", "xaB cd ef|  gh ab|ij kl m||op", (0, 0), ""),
            ("cwz<Esc>0chx<Esc>", "xz cd ef|  gh ab|ij kl m||op", (0, 0), "aB"),
            ("jgU0", "aB cd ef|  GH AB|ij kl m||op", (1, 0), ""),
            ("jjg~h", "aB cd ef|  gh ab|IJ KL M||op", (2, 0), ""),
            ("jjmagU`a", "aB cd ef|  gh ab|IJ KL M||op", (2, 0), ""),
            ("jj3gUh", "aB cd ef|  gh ab|IJ KL M||op", (2, 0), ""),
        ],
    );
}

#[test]
fn gv_selects_what_a_put_put() {
    check(
        "ab cd||ef gh|||xy",
        &[("yw4Gvjdp", "ab cd||ef gh|x||y", (3, 0), "|")],
    );
    check(
        "abcd|abcd|abcd|abcd|abcd",
        &[
            ("<C-v>jly2G<C-v>jjlpgvd", "abcd|cd|cd|cd|abcd", (1, 0), "ab|ab"),
            (
                "<C-v>jjly<C-v>lpgvd",
                "cd|abcd|abcd|abcd|abcd",
                (0, 0),
                "ab|ab|ab",
            ),
            ("ylgg<C-v>jjlpgvd", "cd|acd|acd|abcd|abcd", (0, 0), "a"),
            ("<C-v>jly<C-v>jjlPgvd", "cd|cd|cd|abcd|abcd", (0, 0), "ab|ab"),
        ],
    );
    check(
        "ab cd|ef gh|ij|kl",
        &[
            ("yljvlpgvd", "ab cd| gh|ij|kl", (1, 0), "a"),
            ("Vjpgvd", "kl", (0, 0), "ij"),
            ("Vkp", "ef gh|ij|kl", (0, 0), "ab cd"),
            ("jVkp", "ij|kl", (0, 0), "ab cd|ef gh"),
        ],
    );
}

#[test]
fn a_delete_that_finds_nothing_is_repeated() {
    check(
        "|||",
        &[("dipdip", "", (0, 0), "|||"), ("yipdipdipp", "||||", (1, 0), "|||")],
    );
    check(
        "ab|cd",
        &[
            ("Vjddd", "", (0, 0), "ab|cd"),
            ("Vjddd.p", "|ab|cd", (1, 0), "ab|cd"),
        ],
    );
    check(
        "ab cd||x|cd ab",
        &[
            ("dwjxgg.", "d||x|cd ab", (0, 0), "c"),
            ("dwjXgg.", "cd||x|cd ab", (0, 0), "ab "),
            ("xjsz<Esc>gg.", "z cd|z|x|cd ab", (0, 0), "b"),
            ("dwjdlgg.", "d||x|cd ab", (0, 0), "c"),
        ],
    );
}

#[test]
fn an_object_grows_a_selection_by_words() {
    check(
        "foo||qux|bar baz",
        &[
            ("vlliwd", "ux|bar baz", (0, 0), "foo||q"),
            ("vlliwy", "foo||qux|bar baz", (0, 0), "foo||q"),
            ("vlliw<Esc>", "foo||qux|bar baz", (2, 0), ""),
        ],
    );
    check(
        "abc",
        &[
            ("$vloiwod", "", (0, 0), "abc"),
            ("$vloiwo~", "ABC", (0, 0), ""),
            ("$v$oiwd", "", (0, 0), "abc"),
            ("vloiwd", "c", (0, 0), "ab"),
        ],
    );
    check(
        "ab cd, ef gh|  ij kl||mn op||op",
        &[
            ("$bviwoiwd", "ab cd, ef|  ij kl||mn op||op", (0, 8), " gh"),
            ("$bviwo2iwd", "ab cd, |  ij kl||mn op||op", (0, 6), "ef gh"),
            ("$bviwo3iwd", "ab cd,|  ij kl||mn op||op", (0, 5), " ef gh"),
            ("$bvhiwd", "ab cd, h|  ij kl||mn op||op", (0, 7), "ef g"),
            ("$bvhawd", "ab cd,h|  ij kl||mn op||op", (0, 6), " ef g"),
            ("$bvh9iwd", "h|  ij kl||mn op||op", (0, 0), "ab cd, ef g"),
            ("jwvhiwd", "ab cd, ef gh|j kl||mn op||op", (1, 0), "  i"),
            ("jwvh2iwd", "ab cd, ef j kl||mn op||op", (0, 10), "gh|  i"),
            ("jwvh2awd", "ab cd, j kl||mn op||op", (0, 7), "ef gh|  i"),
            ("3jvkhiwd", "ab cd, ef gh|  ij n op||op", (1, 5), "kl||m"),
            ("3jvkh2iwd", "ab cd, ef gh|  ijn op||op", (1, 4), " kl||m"),
            ("3jwvbiWd", "ab cd, ef gh|  ij kl|p||op", (2, 0), "|mn o"),
            ("j$bvliwd", "ab cd, ef gh|  ij n op||op", (1, 5), "kl||m"),
        ],
    );
}

#[test]
fn an_object_grows_a_selection_by_brackets() {
    check(
        "ef(g) h \"ab\" x|(a b) c|x",
        &[
            ("vli(~", "ef(G) h \"ab\" x|(a b) c|x", (0, 3), ""),
            ("vlli(~", "ef(G) h \"ab\" x|(a b) c|x", (0, 3), ""),
            ("2lvhi(~", "ef(G) h \"ab\" x|(a b) c|x", (0, 3), ""),
        ],
    );
    check(
        "f(a(b)c) (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
        &[
            (
                "3lvli(d",
                "f() (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
                (0, 2),
                "a(b)c",
            ),
            (
                "vli(d",
                "f() (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
                (0, 2),
                "a(b)c",
            ),
            (
                "4lvhi(d",
                "f() (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
                (0, 2),
                "a(b)c",
            ),
            (
                "5lvhi(d",
                "f(a()c) (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
                (0, 4),
                "b",
            ),
            (
                "6lvhi(d",
                "f(a()c) (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
                (0, 4),
                "b",
            ),
            (
                "vllli(d",
                "f() (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
                (0, 2),
                "a(b)c",
            ),
            (
                "jllvli(~",
                "f(a(b)c) (d) x| ef(G) h|{ x|  { y }|} z|()|(|)",
                (1, 4),
                "",
            ),
            (
                "j2lvhi(~",
                "f(a(b)c) (d) x| ef(G) h|{ x|  { y }|} z|()|(|)",
                (1, 4),
                "",
            ),
            (
                "2jvji{d",
                "f(a(b)c) (d) x| ef(g) h|{ x|  {}|} z|()|(|)",
                (3, 3),
                " y ",
            ),
            (
                "3j4lvi{i{d",
                "f(a(b)c) (d) x| ef(g) h|{} z|()|(|)",
                (2, 1),
                " x|  { y }",
            ),
            (
                "3j4lv2i{d",
                "f(a(b)c) (d) x| ef(g) h|{} z|()|(|)",
                (2, 1),
                " x|  { y }",
            ),
            (
                "4lvl2i(d",
                "f() (d) x| ef(g) h|{ x|  { y }|} z|()|(|)",
                (0, 2),
                "a(b)c",
            ),
            (
                "3j4lV2i{d",
                "f(a(b)c) (d) x| ef(g) h|{} z|()|(|)",
                (2, 1),
                " x|  { y }",
            ),
        ],
    );
}

#[test]
fn an_object_grows_a_selection_by_quotes() {
    check(
        "ab cd|ef \"\"|gh \"\"|i",
        &[
            ("2Gfe3lvi\"d", "ab cd|ef |gh \"\"|i", (1, 2), "\"\""),
            ("2G4lvi\"d", "ab cd|ef |gh \"\"|i", (1, 2), "\"\""),
            ("2G$vi\"~j.", "ab cd|ef \"\"|gh \"\"|i", (2, 3), ""),
        ],
    );
    check(
        "ab \"cd\" ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x \"\" y",
        &[
            (
                "4lvli\"d",
                "ab  ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 3),
                "\"cd\"",
            ),
            (
                "4lvi\"i\"d",
                "ab  ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 3),
                "\"cd\"",
            ),
            (
                "4lvi\"oi\"d",
                "ab  ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 3),
                "\"cd\"",
            ),
            (
                "0vla\"d",
                "ab ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 3),
                "\"cd\" ",
            ),
            (
                "7lvhi\"d",
                "ab \"ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 4),
                "cd\" ",
            ),
            (
                "6lvhha\"d",
                "ab  ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 3),
                "\"cd\"",
            ),
            (
                "8lvli\"d",
                "ab \"cd\" ef 'x' \"\" \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 16),
                "gh ij",
            ),
            (
                "8lvlla\"d",
                "ab \"cd\" ef 'x' \"\"|\"\"\"a\" b\"c|x \"\" y",
                (0, 15),
                "\"gh ij\" ",
            ),
            (
                "$vhi\"d",
                "ab \"cd\" ef 'x' \"|\"\"\"a\" b\"c|x \"\" y",
                (0, 15),
                "gh ij\" \"\"",
            ),
            (
                "$bvi\"d",
                "ab \"cd\" ef 'x' \"gh ij\" |\"\"\"a\" b\"c|x \"\" y",
                (0, 22),
                "\"\"",
            ),
            (
                "2G02lvli\"d",
                "ab \"cd\" ef 'x' \"gh ij\" \"\"|\"\" b\"c|x \"\" y",
                (1, 2),
                "\"a\"",
            ),
            (
                "2GvlVi\"d",
                "ab \"cd\" ef 'x' \"gh ij\" \"\"|\" b\"c|x \"\" y",
                (1, 0),
                "\"\"\"a",
            ),
            (
                "3G3lvi\"d",
                "ab \"cd\" ef 'x' \"gh ij\" \"\"|\"\"\"a\" b\"c|x  y",
                (2, 2),
                "\"\"",
            ),
        ],
    );
}

#[test]
fn a_line_end_with_a_count_past_the_last_line() {
    check(
        "ab cd|ef",
        &[
            ("Gv2$d", "ab cd|f", (1, 0), "e"),
            ("Gv2$y", "ab cd|ef", (1, 0), "e"),
            ("Gv2$<Esc>", "ab cd|ef", (1, 0), ""),
            ("Gv3$d", "ab cd|f", (1, 0), "e"),
        ],
    );
    check(
        "ab||cd|ef",
        &[
            ("2D", "cd|ef", (0, 0), "ab|"),
            ("l2D", "a|cd|ef", (0, 0), "b"),
            ("l2Dp", "ab||cd|ef", (0, 1), "b"),
            ("l2C", "a|cd|ef", (0, 1), "b"),
        ],
    );
}

#[test]
fn a_count_before_a_repeat_takes_the_place_of_both() {
    check(
        "ab. cd ef gh ij kl mn||a b||c d||e f|g h i j k l m n",
        &[
            (
                "gU2ap2.",
                "AB. CD EF GH IJ KL MN||A B||c d||e f|g h i j k l m n",
                (0, 0),
                "",
            ),
            (
                "gU2apu3.",
                "AB. CD EF GH IJ KL MN||A B||C D||e f|g h i j k l m n",
                (0, 0),
                "",
            ),
            (
                "d2w2.",
                "gh ij kl mn||a b||c d||e f|g h i j k l m n",
                (0, 0),
                "cd ef ",
            ),
            (
                "d2w3.u.",
                "ij kl mn||a b||c d||e f|g h i j k l m n",
                (0, 0),
                "cd ef gh ",
            ),
            (
                "2d2w3.",
                "mn||a b||c d||e f|g h i j k l m n",
                (0, 0),
                "gh ij kl ",
            ),
            (
                "dw2..",
                "ij kl mn||a b||c d||e f|g h i j k l m n",
                (0, 0),
                "ef gh ",
            ),
            (
                "c2wx<Esc>w3.",
                "x x ij kl mn||a b||c d||e f|g h i j k l m n",
                (0, 2),
                "cd ef gh",
            ),
            (
                "2xw3..",
                ". gh ij kl mn||a b||c d||e f|g h i j k l m n",
                (0, 2),
                "ef ",
            ),
        ],
    );
}

#[test]
fn s_changes_chars_and_a_big_s_lines() {
    check(
        "ab cd|ef gh|ij|kl",
        &[
            ("2S", "|ij|kl", (0, 0), "ab cd|ef gh"),
            ("2Sx<Esc>", "x|ij|kl", (0, 0), "ab cd|ef gh"),
            ("2sx<Esc>", "x cd|ef gh|ij|kl", (0, 0), "ab"),
            ("$3s", "ab c|ef gh|ij|kl", (0, 4), "d"),
            ("G$2sx<Esc>", "ab cd|ef gh|ij|kx", (3, 1), "l"),
        ],
    );
    check(
        "ab|cd",
        &[
            ("sx<Esc>", "xb|cd", (0, 0), "a"),
            ("2sx<Esc>", "x|cd", (0, 0), "ab"),
            ("3sx<Esc>", "x|cd", (0, 0), "ab"),
            ("Sx<Esc>", "x|cd", (0, 0), "ab"),
            ("2Sx<Esc>", "x", (0, 0), "ab|cd"),
            ("\"asx<Esc>", "xb|cd", (0, 0), "a"),
            ("2sx<Esc>j.", "x|x", (1, 0), "cd"),
        ],
    );
}

#[test]
fn a_refused_key_keeps_the_wanted_column() {
    check(
        "abcdef|ab|abcdef|a|abcdef",
        &[
            ("5lj9lj", "abcdef|ab|abcdef|a|abcdef", (2, 5), ""),
            ("5ljljrX", "abcdef|ab|abcdeX|a|abcdef", (2, 5), ""),
            ("$j9ljrX", "abcdef|ab|abcdeX|a|abcdef", (2, 5), ""),
            ("$jljrX", "abcdef|ab|abcdeX|a|abcdef", (2, 5), ""),
            ("5lvjljrX", "abcdeX|XX|XXXXXX|a|abcdef", (0, 5), ""),
            ("h$jljrX", "abcdef|ab|abcdeX|a|abcdef", (2, 5), ""),
            ("5ljmajrX", "abcdef|ab|abcdeX|a|abcdef", (2, 5), ""),
            ("5ljgzjrX", "abcdef|ab|abcdeX|a|abcdef", (2, 5), ""),
            ("$jzajrX", "abcdef|ab|abcdeX|a|abcdef", (2, 5), ""),
            ("4lj<C-\\>djrX", "abcdef|ab|abcdXf|a|abcdef", (2, 4), ""),
        ],
    );
    check(
        "abcdefgh|ab|abcdefgh|a|abcdefgh",
        &[
            ("$vgzjj", "abcdefgh|ab|abcdefgh|a|abcdefgh", (2, 8), ""),
            ("$vmajj", "abcdefgh|ab|abcdefgh|a|abcdefgh", (2, 8), ""),
        ],
    );
    check(
        "abcd|abcdefgh|ab|abcdefgh|abcd",
        &[
            ("$fzj", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$lj", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$%j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$gzj", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$2lj", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$r<Esc>j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$9rxj", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$zaj", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$;j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$,j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$m1j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$<Esc>j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$v%j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 8), ""),
            ("$2<Esc>j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$g<Esc>j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$gvj", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$<C-o>j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
            ("$q1j", "abcd|abcdefgh|ab|abcdefgh|abcd", (1, 7), ""),
        ],
    );
}

#[test]
fn a_block_changed_again_keeps_the_marks() {
    check(
        "aB cd ef|  gh ab|ij kl m|op",
        &[
            (
                "wmz0<C-v>jrxu<C-r>`zx",
                "xB d ef|x gh ab|ij kl m|op",
                (0, 3),
                "c",
            ),
            (
                "wmz0<C-v>j>u<C-r>`zx",
                "\taBcd ef|\t  gh ab|ij kl m|op",
                (0, 3),
                " ",
            ),
            ("wmz0<C-v>jdu<C-r>`zx", "B c ef| gh ab|ij kl m|op", (0, 3), "d"),
        ],
    );
    check(
        "ab cd ef|gh ij kl|mn op qr",
        &[
            ("wmz0<C-v>jrxu<C-r>`zx", "xb d ef|xh ij kl|mn op qr", (0, 3), "c"),
            ("wmz0<C-v>jUu<C-r>`zx", "Ab d ef|Gh ij kl|mn op qr", (0, 3), "c"),
            ("wmz0<C-v>j~u<C-r>`zx", "Ab d ef|Gh ij kl|mn op qr", (0, 3), "c"),
            (
                "wmz0<C-v>j>u<C-r>`zx",
                "\tabcd ef|\tgh ij kl|mn op qr",
                (0, 3),
                " ",
            ),
            ("wmz0<C-v>jdu<C-r>`zx", "b c ef|h ij kl|mn op qr", (0, 3), "d"),
        ],
    );
}

#[test]
fn ctrl_backslash_leaves_insert_and_no_key_after_it_is_run() {
    check(
        "aB cd ef|  gh ab|ij kl m||op",
        &[
            ("i<C-\\><C-n>x", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("A<C-\\><C-n>x", "aB cd e|  gh ab|ij kl m||op", (0, 6), "f"),
            ("ia<C-\\><C-g>x", "aB cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("Ra<C-\\><C-n>x", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("3ia<C-\\><C-n>x", "aB cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            (
                "<C-v>jIz<C-\\><C-n>x",
                "aB cd ef|z  gh ab|ij kl m||op",
                (0, 0),
                "z",
            ),
        ],
    );
}

#[test]
fn a_repeated_numbered_put_takes_the_next_register() {
    check(
        "a|b|c|d|e",
        &[
            ("dddddd\"1p.", "d|c|b|e", (2, 0), "c"),
            ("dddddd\"1p..", "d|c|b|a|e", (3, 0), "c"),
            ("dddddd\"1P.", "b|c|d|e", (0, 0), "c"),
            ("dddddd\"1p..u", "d|c|b|e", (2, 0), "c"),
            ("dddddd\"1p2.", "d|c|b|b|e", (2, 0), "c"),
            ("dddddd\"9p.", "d|e", (0, 0), "c"),
            ("dddddd\"ap.", "d|e", (0, 0), "c"),
            ("dddddd\"1pj\"2p.", "d|c|e|b|a", (4, 0), "c"),
            ("dddddd\"1p.dd\"1p.", "d|c|e|b|c", (4, 0), "b"),
            ("dddddd\"1pu.", "d|b|e", (1, 0), "c"),
        ],
    );
}

#[test]
fn a_star_in_a_selection_searches_for_it() {
    check(
        "ab cd|x ab|cd ab|ab|z",
        &[
            ("v*x", "ab cd|x b|cd ab|ab|z", (1, 2), "a"),
            ("wv*x", "ab cd|x ab|d ab|ab|z", (2, 0), "c"),
            ("v#x", "ab cd|x ab|cd ab|b|z", (3, 0), "a"),
            ("v*<Esc>x", "ab cd|x b|cd ab|ab|z", (1, 2), "a"),
            ("wvb*x", "b cd|x ab|cd ab|ab|z", (0, 0), "a"),
        ],
    );
}

#[test]
fn a_register_is_for_the_command_after_it() {
    check(
        "ab cd|ef gh|ij",
        &[
            ("yyV\"ahd\"aP", "ef gh|ij", (0, 0), "ab cd"),
            ("yyV\"ahdP", "ab cd|ef gh|ij", (0, 0), "ab cd"),
            ("yyv\"ald\"aP", " cd|ef gh|ij", (0, 0), "ab"),
            ("yyv\"alhx\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("\"alx\"aP", "a cd|ef gh|ij", (0, 1), "b"),
            ("\"ajx\"aP", "ab cd|f gh|ij", (1, 0), "e"),
            ("yyv\"aox\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("yyv\"aiwx\"aP", " cd|ef gh|ij", (0, 0), "ab"),
            ("yy\"a3lxP", "ab cd|ef gh|ij", (0, 3), "c"),
            ("\"a<Esc>xP", "ab cd|ef gh|ij", (0, 0), "a"),
            ("\"amax\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("\"aVjy\"aP", "ab cd|ef gh|ij", (0, 0), "ab cd|ef gh"),
            ("\"av<Esc>x\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("\"aix<Esc>x\"aP", "ab cd|ef gh|ij", (0, 0), "x"),
            ("\"arzx\"aP", "b cd|ef gh|ij", (0, 0), "z"),
            ("\"aggx\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("\"auyl\"aP", "ab cd|ef gh|ij", (0, 0), "a"),
            ("\"aJx\"aP", "ab cdef gh|ij", (0, 5), " "),
            ("\"a.x\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("\"adfzx\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("\"ad<Esc>x\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("\"agvx\"aP", "b cd|ef gh|ij", (0, 0), "a"),
            ("v\"aojy\"aP", "ab cd|ef gh|ij", (0, 0), "ab cd|e"),
            ("v\"aVd\"aP", "ef gh|ij", (0, 0), "ab cd"),
            ("v\"arzx\"aP", "b cd|ef gh|ij", (0, 0), "z"),
            ("v\"aUx\"aP", "b cd|ef gh|ij", (0, 0), "A"),
        ],
    );
}

#[test]
fn a_refused_key_stops_a_macro_and_esc_does_not() {
    check(
        "aB cd ef|  gh ab|ij kl m||op",
        &[
            ("qagzxq@a", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("qa<C-\\>dxq@a", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("qa\"!xq@a", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("qam!xq@a", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("qavgz<Esc>xq@a", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("qadi(xq@a", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            ("qayi(xq@a", "B cd ef|  gh ab|ij kl m||op", (0, 0), "a"),
            (
                "jjjqacla<Esc>0kq@a",
                "aB cd ef|  gh ab|aj kl m|a|op",
                (1, 0),
                "i",
            ),
        ],
    );
    check(
        "ab cd ef|gh",
        &[
            ("qag<Esc>xq@a", " cd ef|gh", (0, 0), "b"),
            ("qam1xq@a", " cd ef|gh", (0, 0), "b"),
            ("qav<C-\\><C-n>xq@a", " cd ef|gh", (0, 0), "b"),
        ],
    );
}

#[test]
fn a_repeat_over_a_tab_starts_at_its_last_cell() {
    check(
        "\tab|ab cd|\tcd",
        &[
            ("j0v>gg03.", "\t\tab|\tab cd|\tcd", (0, 1), ""),
            ("j0vl~gg03.", "\tab|AB cd|\tcd", (0, 2), ""),
            ("j0vldgg02.", "\tab| cd|\tcd", (0, 2), "ab"),
            ("j0viwUG02.", "\tab|AB cd|\tcd", (2, 2), ""),
            ("j0viwcQ<Esc>gg02.", "Q cd|\tcd", (0, 0), "\tab|Q"),
        ],
    );
}

#[test]
fn a_closed_pair_ahead_is_not_the_one_around() {
    check(
        "a) (b) c|x",
        &[
            ("di(", "a) (b) c|x", (0, 0), ""),
            ("vi(d", ") (b) c|x", (0, 0), "a"),
            ("vli(d", " (b) c|x", (0, 0), "a)"),
            ("ci(z<Esc>", "a) (b) c|x", (0, 0), ""),
            ("ya(", "a) (b) c|x", (0, 0), ""),
        ],
    );
}

#[test]
fn a_put_of_an_empty_register_is_repeated() {
    check(
        "a|b|c|d|e",
        &[
            ("dd\"9p.", "b|c|d|e", (0, 0), "a"),
            ("dd\"ap.", "b|c|d|e", (0, 0), "a"),
            ("ddyy\"9p.", "b|c|d|e", (0, 0), "b"),
            ("dd\"9pj.", "b|c|d|e", (1, 0), "a"),
            ("dd3\"9p.", "b|c|d|e", (0, 0), "a"),
            ("dd\"9P.", "b|c|d|e", (0, 0), "a"),
        ],
    );
}

#[test]
fn a_quote_first_on_its_line_is_reached_backwards() {
    check(
        "zz|\"ab\"c|x",
        &[
            ("j3lv3hi\"d", "zz|\"c|x", (1, 1), "ab\""),
            ("j4lv1hi\"d", "zz|\"|x", (1, 0), "ab\"c"),
            ("j2lvhi\"~", "zz|\"AB\"c|x", (1, 0), ""),
            ("j2lv2hi\"y", "zz|\"ab\"c|x", (1, 1), "ab"),
            ("j2lv2hi\"<Esc>rX", "zz|\"Xb\"c|x", (1, 1), ""),
            ("j2lv2ha\"d", "zz|\"c|x", (1, 0), "\"ab"),
        ],
    );
}

#[test]
fn a_word_ahead_that_is_not_there_does_not_stop_a_macro() {
    check(
        "abc|",
        &[
            ("qadw^kiQ<Esc>qj@a", "QQ|", (0, 0), "abc"),
            ("qayw^kiQ<Esc>qj@a", "QQabc|", (0, 0), ""),
            ("qagUw^kiQ<Esc>qj@a", "QQABC|", (0, 0), ""),
            ("Gqadw^kiQ<Esc>qG@a", "QQabc|", (0, 0), ""),
            ("Gqayw^kiQ<Esc>qG@a", "QQabc|", (0, 0), ""),
            ("GqagUw^kiQ<Esc>qG@a", "QQabc|", (0, 0), ""),
            ("Gqade^kiQ<Esc>qG@a", "QQabc|", (0, 0), ""),
            ("Gqad2w^kiQ<Esc>qG@a", "QQabc|", (0, 0), ""),
            ("Gqaye^kiQ<Esc>qG@a", "QQabc|", (0, 0), ""),
            ("Gcwfoo<Esc>", "abc|foo", (1, 2), ""),
            ("Gde", "abc|", (1, 0), ""),
            ("Gdge", "ab", (0, 1), "c"),
            ("Gqadb^kiQ<Esc>qG@a", "Q", (0, 0), "abc"),
        ],
    );
}

#[test]
fn a_put_or_a_join_of_nothing_in_a_macro() {
    check(
        "abc|de",
        &[
            ("$qa\"_piQ<Esc>q@a", "abQQc|de", (0, 2), ""),
            ("$qa\"_PiQ<Esc>q@a", "abQQc|de", (0, 2), ""),
            ("$qa\"9piQ<Esc>q@a", "abQc|de", (0, 2), ""),
            ("G$qadeiQ<Esc>q@a", "abc|Q", (1, 0), "Qd"),
            ("GqaJiQ<Esc>q@a", "abc|Qde", (1, 0), ""),
            ("Gqa3JiQ<Esc>q@a", "abc|QQde", (1, 0), ""),
        ],
    );
}

#[test]
fn a_count_before_a_repeat_goes_before_a_shift() {
    check(
        "\t\t\ta|\t\t\tb|\t\t\tc|\t\t\td|\t\t\te|\t\t\tf",
        &[
            ("<lt>2j3.", "\ta|\tb|\tc|\t\td|\t\t\te|\t\t\tf", (0, 0), ""),
            ("<lt>2j2.", "\ta|\tb|\tc|\t\t\td|\t\t\te|\t\t\tf", (0, 0), ""),
            (
                "2<lt><lt>3.",
                "\ta|\tb|\t\tc|\t\t\td|\t\t\te|\t\t\tf",
                (0, 0),
                "",
            ),
        ],
    );
}

#[test]
fn a_count_and_a_put_over_a_backward_selection() {
    check(
        "ab cd ef gh",
        &[
            ("2wd02.", "ef gh", (0, 0), "ab cd "),
            ("$d02.", "h", (0, 0), "ab cd ef g"),
            ("wd0$3.", "h", (0, 0), "cd ef g"),
            ("yiwwlvhpgv<Esc>rX", "ab aX ef gh", (0, 4), "cd"),
            ("yiww$vbpgv<Esc>rX", "ab cd ef aX", (0, 10), "gh"),
            ("yiwwlvhPgv<Esc>rX", "ab aX ef gh", (0, 4), "ab"),
            ("yiwwlvhpgvohd", "ab ef gh", (0, 2), " ab"),
        ],
    );
}
