//! A key as the number the keyboard carries.

use reovim_client_api::{Key, notation::keys};

/// Every key there is, in the order `Key` declares them.
fn every() -> Vec<Key> {
    let named = [
        Key::Enter,
        Key::ShiftEnter,
        Key::CtrlEnter,
        Key::Tab,
        Key::Backspace,
        Key::Delete,
        Key::Left,
        Key::Right,
        Key::Up,
        Key::Down,
        Key::Home,
        Key::End,
        Key::Esc,
    ];
    let chars = ['a', '0', ' ', 'é', '한', '\u{10ffff}'];
    let mut keys: Vec<Key> = named.into();
    keys.extend(chars.map(Key::Char));
    keys.extend(chars.map(Key::Ctrl));
    keys.extend(chars.map(Key::Alt));
    keys.extend([0, 7, u32::MAX].map(Key::Paste));
    keys
}

#[test]
fn a_key_is_its_code_and_back() {
    for key in every() {
        assert_eq!(Key::of(key.code()), Some(key), "{key:?}");
    }
    assert_eq!(Key::of(u64::from('x')), Some(Key::Char('x')));
    assert_eq!(Key::Delete.code(), 0x11_000c);
    assert_eq!(keys("<Del>"), Some([Key::Delete].into()));
    assert_eq!(Key::of(0x11_000d), None, "no such named key");
    assert_eq!(Key::of(0xd800), None, "not a char");
    assert_eq!(Key::of(u64::MAX), None, "not a char either");
}
