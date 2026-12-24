//! `iw`, `aw`, `iW` and `aW` with counts, over lines and in Visual mode,
//! as Neovim 0.13.0 has them. `|` ends a line.
mod common;

use common::host::check;

#[test]
fn too_few_words_leave_the_cursor_where_they_end() {
    check(
        "ab cd|ef gh",
        &[
            ("daw", "cd|ef gh", (0, 0), "ab "),
            ("9daw", "ab cd|ef gh", (1, 4), ""),
            ("9diw", "ab cd|ef gh", (1, 4), ""),
            ("9caw", "ab cd|ef gh", (1, 4), ""),
            ("9yiw", "ab cd|ef gh", (1, 4), ""),
            ("9gUaW", "ab cd|ef gh", (1, 4), ""),
            ("j9daw", "ab cd|ef gh", (1, 4), ""),
            ("jw3daw", "ab cd|ef gh", (1, 4), ""),
            ("jw2yaw", "ab cd|ef gh", (1, 4), ""),
            ("9dawk", "ab cd|ef gh", (0, 4), ""),
            ("9dawx", "ab cd|ef g", (1, 3), "h"),
        ],
    );
    check(
        "ab  |  ",
        &[
            ("jdaw", "ab  |  ", (1, 1), ""),
            ("jcaw", "ab  |  ", (1, 1), ""),
            ("jyaW", "ab  |  ", (1, 1), ""),
            ("$daw", "ab  |  ", (1, 1), ""),
            ("2daw", "ab  |  ", (1, 1), ""),
        ],
    );
}

#[test]
fn a_count_takes_empty_lines_by_the_rule_for_exclusive_moves() {
    check(
        "ab||cd",
        &[
            ("l2diw", "cd", (0, 0), "ab|"),
            ("2diw", "cd", (0, 0), "ab|"),
            ("2yiw", "ab||cd", (0, 0), "ab|"),
            ("2ciwQ<Esc>", "Q|cd", (0, 0), "ab|"),
            ("l2ciwQ<Esc>", "Q|cd", (0, 0), "ab|"),
            ("3diw", "", (0, 0), "ab||cd"),
            ("j2diw", "ab", (0, 0), "|cd"),
            ("j3diw", "ab||cd", (2, 1), ""),
        ],
    );
    check(
        "|| ab|",
        &[
            ("2diw", " ab|", (0, 1), "|"),
            ("3diw", "", (0, 0), "|| ab"),
            ("2yiw", "|| ab|", (0, 0), "|"),
            ("j2diw", "|ab|", (1, 0), "| "),
            ("j2ciwQ<Esc>", "|Qab|", (1, 0), "| "),
            ("2diwP", "|| ab|", (0, 0), "|"),
        ],
    );
}

#[test]
fn a_count_in_visual_mode_goes_back_over_the_words_before_an_empty_line() {
    check(
        "ab cd|",
        &[
            ("jviwd", "ab c", (0, 3), "d"),
            ("jv2iwd", "ab ", (0, 2), "cd"),
            ("jv3iwd", "ab", (0, 1), " cd"),
            ("jv4iwd", "", (0, 0), "ab cd"),
            ("jv5iw", "ab cd|", (0, 0), ""),
            ("jv2awd", "ab cd|", (1, 0), ""),
            ("jv2iwod", "ab ", (0, 2), "cd"),
        ],
    );
    check(
        "a.b c||",
        &[
            ("jjv2iwd", "a.b ", (0, 3), "c|"),
            ("jjv3iWd", "a.b", (0, 2), " c|"),
            ("jv2iwd", "a.b c|", (1, 0), ""),
        ],
    );
}

#[test]
fn a_selection_grows_by_words_on_the_side_of_the_cursor() {
    check(
        "ab cd ef|gh ij",
        &[
            ("wviwiwd", "ab ef|gh ij", (0, 3), "cd "),
            ("wvawawd", "ab |gh ij", (0, 2), "cd ef"),
            ("wvlawd", "ab |gh ij", (0, 2), "cd ef"),
            ("wvliwd", "ab ef|gh ij", (0, 3), "cd "),
            ("wlvhiwd", "ab ef|gh ij", (0, 2), " cd"),
            ("wlvhawd", " ef|gh ij", (0, 0), "ab cd"),
            ("wlvh2awd", " ef|gh ij", (0, 0), "ab cd"),
            ("wlviwoiwd", "ab ef|gh ij", (0, 2), " cd"),
            ("jwvhaWd", "ab cd ef|j", (1, 0), "gh i"),
            ("wVawd", "ab ef|gh ij", (0, 3), "cd "),
            ("wVjawd", "ab ", (0, 2), "cd ef|gh ij"),
            ("jw<C-v>hiwd", "ab cd ef|j", (1, 0), "gh i"),
            ("wv9aw", "ab cd ef|gh ij", (1, 5), ""),
            ("w9viwd", "ab  ij", (0, 3), "cd ef|gh"),
        ],
    );
}

#[test]
fn a_word_from_an_empty_line_takes_it_whole() {
    check(
        "||ab|  cd",
        &[
            ("dw", "|ab|  cd", (0, 0), ""),
            ("d2w", "ab|  cd", (0, 0), "|"),
            ("jdw", "|ab|  cd", (1, 0), ""),
            ("yw", "||ab|  cd", (0, 0), ""),
            ("ywP", "|||ab|  cd", (0, 0), ""),
            ("cwx<Esc>", "x||ab|  cd", (0, 0), ""),
            ("gUw", "||ab|  cd", (0, 0), ""),
            ("jdwP", "||ab|  cd", (1, 0), ""),
        ],
    );
}

#[test]
fn a_change_of_nothing_empties_the_register() {
    check(
        "ab||cd",
        &[
            ("xjciwQ<Esc>", "b|Q|cd", (1, 0), ""),
            ("xjCQ<Esc>", "b|Q|cd", (1, 0), ""),
            ("xjdiw", "b||cd", (1, 0), "a"),
            ("xjD", "b||cd", (1, 0), "a"),
            ("xjsQ<Esc>", "b|Q|cd", (1, 0), "a"),
            ("xjx", "b||cd", (1, 0), "a"),
        ],
    );
}

#[test]
fn a_refused_object_is_no_part_of_a_repeat() {
    check(
        "ab cd||ef gh|",
        &[
            ("G0vaw>2G0.", "ab cd||ef gh|", (1, 0), ""),
            ("G0vawd2G0.", "ab cd|ef gh|", (1, 0), ""),
            ("G0v3aw>gg0.", "\tab cd||ef gh|", (0, 0), ""),
            ("G0v3awd2G$.", "ab cd|ef gh|", (1, 0), ""),
            ("G0Vawrxgg0.", "xxxxx||ef gh|", (0, 0), ""),
        ],
    );
    check(
        "|a b|",
        &[
            ("G0Vjaw>2G$.", "|\ta b|", (1, 3), ""),
            ("2G0vjiw>2G$.", "|\t\ta b|", (1, 4), ""),
            ("2G0vj3aw~2G0.", "|a b|", (1, 0), ""),
        ],
    );
}

#[test]
fn words_are_of_one_script() {
    check(
        "x界 カaあア b|αβ.漢字かな 😀c",
        &[
            ("w", "x界 カaあア b|αβ.漢字かな 😀c", (0, 1), ""),
            ("wdw", "xカaあア b|αβ.漢字かな 😀c", (0, 1), "界 "),
            ("dw", "界 カaあア b|αβ.漢字かな 😀c", (0, 0), "x"),
            ("www", "x界 カaあア b|αβ.漢字かな 😀c", (0, 4), ""),
            ("j$b", "x界 カaあア b|αβ.漢字かな 😀c", (1, 8), ""),
            ("je", "x界 カaあア b|αβ.漢字かな 😀c", (1, 1), ""),
            ("jww", "x界 カaあア b|αβ.漢字かな 😀c", (1, 3), ""),
            ("$db", "x界 カaあb|αβ.漢字かな 😀c", (0, 6), "ア "),
            ("jwwyiwP", "x界 カaあア b|αβ.漢字漢字かな 😀c", (1, 4), "漢字"),
        ],
    );
}
