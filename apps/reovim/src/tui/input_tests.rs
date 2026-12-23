//! What acts while long work runs, and what waits for its end.

use std::collections::VecDeque;

use reovim_host::term::{Event, Key, Pointer};

use super::input::{acting_of, kept};
use super::typed::pending_input;

const PRESS: Event = Event::Pointer(Pointer {
    row: 1,
    col: 1,
    action: 1,
    button: 1,
    modifiers: 0,
    dy: 0,
    dx: 0,
});

fn next(queued: &mut VecDeque<Event>, admit: bool) -> Option<Event> {
    pending_input(queued, admit, &mut |_| Ok(None))
        .unwrap_or_else(|fail| panic!("{fail}"))
}

#[test]
fn keys_and_the_mouse_wait_in_order_while_work_runs() {
    let mut queued = VecDeque::new();
    let typed = [Event::Key(Key::Char('j')), PRESS, Event::Key(Key::Esc)];
    for event in typed {
        assert_eq!(kept(&mut queued, Some(event)), None);
    }
    assert_eq!(kept(&mut queued, None), None);
    assert_eq!(kept(&mut queued, Some(Event::Resize)), Some(Event::Resize));
    assert_eq!(next(&mut queued, false), None);
    assert_eq!(typed.map(Some), [(); 3].map(|()| next(&mut queued, true)));
    assert_eq!(next(&mut queued, true), None);
}

#[test]
fn ctrl_c_acts_at_once_and_drops_what_was_typed_before_it() {
    let mut queued = VecDeque::from([Event::Key(Key::Char('j')), PRESS]);
    let ctrl_c = Some(Event::Key(Key::Ctrl('c')));
    assert_eq!(kept(&mut queued, ctrl_c), ctrl_c);
    assert_eq!(next(&mut queued, true), None);
}

#[test]
fn one_turn_takes_all_that_came_before_ctrl_c() {
    let mut queued = VecDeque::new();
    let ctrl_c = Some(Event::Key(Key::Ctrl('c')));
    let after = Event::Key(Key::Char('k'));
    let before = [PRESS, Event::Key(Key::Char('j'))];
    let mut come = before.into_iter().cycle().take(300).chain(ctrl_c);
    let acts = acting_of(&mut queued, Some(PRESS), &mut || Ok(come.next()));
    assert_eq!(acts.unwrap_or_else(|fail| panic!("{fail}")), ctrl_c);
    assert_eq!(next(&mut queued, true), None);
    let mut come = std::iter::once(after);
    let acts = acting_of(&mut queued, Some(PRESS), &mut || Ok(come.next()));
    assert_eq!(acts.unwrap_or_else(|fail| panic!("{fail}")), None);
    assert_eq!(queued, [PRESS, after], "in their order");
}

#[test]
fn a_paste_without_an_end_gives_the_turn_back() {
    let most = 1 << 19;
    let mut queued = VecDeque::new();
    let mut turn = || {
        let before = queued.len();
        let acts = acting_of(&mut queued, Some(PRESS), &mut || Ok(Some(PRESS)));
        assert!(acts.is_ok_and(|event| event.is_none()));
        (before, queued.len())
    };
    assert!(turn().1 < most, "the time of a turn ends");
    while turn().1 < most {}
    assert_eq!(turn(), (most, most + 1), "one a turn from then on");
}
