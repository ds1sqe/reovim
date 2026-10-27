use super::*;

#[test]
fn pending_and_uncertain_flushes_have_distinct_visible_marks() {
    let mut status = draft::Status {
        pending: true,
        uncertain: false,
        error: String::new(),
        notice: 0,
        message: String::new(),
        held: false,
    };
    assert_eq!(flush_word(&status), "[~]");
    status.uncertain = true;
    status.error = String::from("cancelled");
    assert_eq!(flush_word(&status), "[?] cancelled");
    status.pending = false;
    status.uncertain = false;
    assert_eq!(flush_word(&status), "cancelled");
}
