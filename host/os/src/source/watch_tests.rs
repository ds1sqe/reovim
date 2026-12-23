use super::Told::{Attributes, Closed, Nothing, Written};
use super::native::hear;
use rustix::fs::inotify::ReadFlags;

#[test]
fn a_lost_event_counts_as_a_write() {
    for (event, expected) in [
        (ReadFlags::ATTRIB, Attributes),
        (ReadFlags::MOVE_SELF, Attributes),
        (ReadFlags::CLOSE_WRITE, Closed),
        (ReadFlags::MODIFY, Written),
        (ReadFlags::QUEUE_OVERFLOW, Written),
    ] {
        assert_eq!(hear(event), expected, "{event:?}");
    }
}

#[test]
fn a_new_change_time_needs_a_reason() {
    for (told, kept) in [
        // Unchanged, changed, and changed with its name.
        (Nothing, [true, false, true]),
        (Attributes, [true, true, true]),
        (Closed, [true, false, false]),
        // The clock of the times may not have moved since the last look.
        (Written, [false, false, false]),
    ] {
        let looks = [(false, false), (true, false), (true, true)];
        let keeps = looks.map(|(changed, moved)| told.keeps(changed, moved));
        assert_eq!(keeps, kept, "{told:?}");
    }
}
