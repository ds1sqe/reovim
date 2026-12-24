//! Where the spelling of a place stops.

use reovim_client_api::reference::place;

#[test]
fn a_place_ends_where_a_reference_may() {
    for (text, read) in [
        ("12", Some("12")),
        ("12:9", Some("12:9")),
        ("12-14", Some("12-14")),
        ("12.9-14", Some("12.9-14")),
        ("12.9-14.2", Some("12.9-14.2")),
        ("12:9-14:2", Some("12:9-14:2")),
        ("12:9:", Some("12:9")),
        ("12:text", Some("12")),
        ("12-14: text", Some("12-14")),
        ("12.).", Some("12")),
        ("12, and", Some("12")),
        ("", None),
        ("a12", None),
        ("12a", None),
        ("12.9", None),
        ("12.md", None),
        ("12-zz", None),
        ("12:9-14", Some("12:9-14")),
        ("12-14:3", Some("12-14:3")),
        ("12.9-14:2", None),
        ("12:9:3", None),
        ("12:99999999999999999999", None),
    ] {
        assert_eq!(place(text).map(|(_, read)| read), read, "{text}");
    }
}
