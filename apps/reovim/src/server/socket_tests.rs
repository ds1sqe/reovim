//! Where an editor listens when the default socket cannot be had.

use super::*;

/// Listen at a default name that `spoil` made unusable, as the bare editor
/// does. What it said where only that name was given comes back.
fn beside<T>(test: &str, spoil: impl FnOnce(&str) -> T) -> String {
    let dir = format!("reovim-socket-{}-{test}", std::process::id());
    let dir = std::env::temp_dir().join(dir);
    std::fs::create_dir(&dir).unwrap();
    let name = |name: &str| dir.join(name).to_str().unwrap().to_string();
    let (default, own) = (name("reovim.sock"), name("reovim-1.sock"));
    let _held = spoil(&default);
    let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
    let (wake, _waiting) = wake::pair().unwrap();
    let listen = |own| Links::listen_free((&default, own), &wake, &kernel);
    let links = listen(Some(&own)).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(links.socket(), own);
    link::open(&own).unwrap();
    drop(links);
    assert!(std::fs::symlink_metadata(&default).is_ok(), "it was removed");
    let said = listen(None).err().unwrap().to_string();
    std::fs::remove_dir_all(dir).unwrap();
    said.replace(&default, "NAME")
}

#[test]
fn a_bare_editor_passes_a_server_that_answers() {
    let said = beside("answers", |name| link::listen(name).ok());
    assert_eq!(
        said,
        "NAME: a server answers there already, \
         `reovim tui --socket NAME` attaches to it"
    );
}

#[test]
fn a_bare_editor_leaves_what_is_not_a_socket() {
    let said = beside("file", |name| std::fs::write(name, "text").unwrap());
    assert_eq!(said, "NAME: not a socket");
    let said = beside("dir", |name| std::fs::create_dir(name).unwrap());
    assert_eq!(said, "NAME: not a socket");
}

#[test]
fn a_bare_editor_starts_in_a_directory_that_stays_locked() {
    let said = beside("locked", |name| {
        std::fs::write(name, "").unwrap();
        let dir = std::path::Path::new(name).parent().unwrap();
        let held = std::fs::File::open(dir).unwrap();
        held.lock_shared().unwrap();
        held
    });
    assert_eq!(
        said,
        "NAME: another program keeps the directory locked, waited 2 seconds"
    );
}
