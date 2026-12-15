use super::{cat, said, three, typed};

#[test]
fn help_names_a_group() {
    let (_rig, mut tui, host, _) = three("group-help");
    typed(&host, &mut tui, ":help \"bind\"<CR>");
    let help = said(&mut tui);
    assert!(help.contains(r#"bind -group <Leader>n "notes""#), "{help}");
}

#[test]
fn a_bad_name_leaves_the_script_alone() {
    let (_rig, mut tui, host, _) = three("group-errors");
    let before = cat(&host, "keymap");
    let long = format!("x \"{}\"", "a".repeat(257));
    for (tail, reason) in [
        ("-group x notes", "quoted"),
        ("-group x y \"notes\"", "one prefix"),
        ("-group -in a=b x \"notes\"", "-in"),
        ("-in a=b -group x \"notes\"", "-in"),
        (&format!("-group {long}"), "256"),
    ] {
        typed(&host, &mut tui, &format!(":bind {tail}<CR>"));
        let message = said(&mut tui);
        assert!(message.contains(reason), "{tail}: {message}");
        assert_eq!(cat(&host, "keymap"), before);
    }
    typed(&host, &mut tui, ":bind -group x \"one\"<CR>");
    typed(&host, &mut tui, ":bind -group x \"two\"<CR>");
    let script = cat(&host, "keymap");
    assert!(script.contains("bind -group x \"two\"\n"), "{script}");
    assert!(!script.contains("bind -group x \"one\""));
}

#[test]
fn group_replays_beside_a_short_binding_and_a_bad_script_stops() {
    let (rig, mut tui, host, _) = three("group-source");
    let line = r#"bind -group x "my \"notes\"""#;
    typed(&host, &mut tui, ":bind x 2<CR>:bind xy 3<CR>");
    let before = cat(&host, "keymap");
    typed(&host, &mut tui, &format!(":{line}<CR>"));
    let script = cat(&host, "keymap");
    assert!(script.lines().any(|s| s == line), "{script}");
    assert!(script.contains("bind x 2\n"), "{script}");
    rig.file("saved", script.as_bytes());
    typed(&host, &mut tui, ":bind -group x \"\"<CR>");
    assert_eq!(cat(&host, "keymap"), before);
    typed(&host, &mut tui, ":source saved<CR>");
    assert_eq!(cat(&host, "keymap"), script);
    rig.file("bad", b"bind x 1\nbind -group x broken\n");
    typed(&host, &mut tui, ":source bad<CR>");
    assert!(said(&mut tui).contains("quoted"));
    assert_eq!(cat(&host, "keymap"), script);
}

#[test]
fn unknown_group_key_stops_the_script_before_the_first_binding() {
    let (rig, mut tui, host, _) = three("bad-group-key");
    let before = cat(&host, "keymap");
    rig.file("bad", b"bind zy 2\nbind -group <BadKey>x \"notes\"\n");
    typed(&host, &mut tui, ":source bad<CR>");
    let message = said(&mut tui);
    assert_eq!(cat(&host, "keymap"), before, "{message}");
    assert!(message.contains("/bad:2:1: E474"), "{message}");
    assert!(message.contains("group prefix"), "{message}");
}
