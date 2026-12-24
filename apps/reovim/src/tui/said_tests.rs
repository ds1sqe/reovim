//! When a Ctrl-C under a silent server ends the editor.

use super::{Said, term};

#[test]
fn only_two_ctrl_c_in_a_row_behind_the_row_that_says_so_leave() {
    let stop = term::Event::Key(term::Key::Ctrl('c'));
    let other = term::Event::Key(term::Key::Char('x'));
    let mut said = Said::default();
    for event in [&stop, &stop, &stop] {
        assert!(said.leaves(Some(event)).is_ok());
    }
    said = Said { told: true, ..Said::default() };
    for event in [&stop, &other, &stop, &other] {
        assert!(said.leaves(Some(event)).is_ok());
    }
    assert_eq!(said.stops, 0);
    assert!(said.leaves(Some(&stop)).is_ok());
    assert!(said.leaves(Some(&term::Event::Resize)).is_ok());
    assert_eq!(said.stops, 1);
}
