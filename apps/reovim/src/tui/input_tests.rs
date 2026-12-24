//! What acts while long work runs, and what waits for its end.

use std::collections::VecDeque;

use reovim_host::term::{Event, Key, Paste, Pointer, Refused};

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

const CTRL_C: Event = Event::Key(Key::Ctrl('c'));

fn next(queued: &mut VecDeque<Event>, admit: bool) -> Option<Event> {
    pending_input(queued, admit, &mut |_| Ok(None))
        .unwrap_or_else(|fail| panic!("{fail}"))
}

#[test]
fn keys_and_the_mouse_wait_in_order_while_work_runs() {
    let mut queued = VecDeque::new();
    let paste = || Event::Paste(Paste::new(vec![b'x'; 1 << 20]));
    let typed =
        || [Event::Key(Key::Char('j')), PRESS, paste(), Event::Key(Key::Esc)];
    for event in typed() {
        assert_eq!(kept(&mut queued, Some(event)), None);
    }
    assert_eq!(kept(&mut queued, None), None);
    assert_eq!(kept(&mut queued, Some(Event::Resize)), Some(Event::Resize));
    assert_eq!(next(&mut queued, false), None);
    assert_eq!(queued.len(), 4, "a paste is one event");
    assert_eq!(typed().map(Some), [(); 4].map(|()| next(&mut queued, true)));
    assert_eq!(next(&mut queued, true), None);
}

#[test]
fn ctrl_c_acts_at_once_and_drops_what_was_typed_before_it() {
    // Also the one that gives up a paste without an end.
    let given_up = || Event::Paste(Paste::refused(Refused::GivenUp));
    for (ctrl_c, acts) in [(CTRL_C, CTRL_C), (given_up(), given_up())] {
        let mut queued = VecDeque::from([Event::Key(Key::Char('j')), PRESS]);
        assert_eq!(kept(&mut queued, Some(ctrl_c)), Some(acts));
        assert_eq!(next(&mut queued, true), None);
    }
}

#[test]
fn one_turn_takes_all_that_came_before_ctrl_c() {
    let mut queued = VecDeque::new();
    let after = || Event::Key(Key::Char('k'));
    let before = || [PRESS, Event::Key(Key::Char('j'))];
    let mut come = (0..150).flat_map(|_| before()).chain([CTRL_C]);
    let acts = acting_of(&mut queued, Some(PRESS), &mut || Ok(come.next()));
    assert_eq!(acts.unwrap_or_else(|fail| panic!("{fail}")), Some(CTRL_C));
    assert_eq!(next(&mut queued, true), None);
    let mut come = std::iter::once(after());
    let acts = acting_of(&mut queued, Some(PRESS), &mut || Ok(come.next()));
    assert_eq!(acts.unwrap_or_else(|fail| panic!("{fail}")), None);
    assert_eq!(queued, [PRESS, after()], "in their order");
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
