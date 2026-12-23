//! The answer to a refused save comes before any one of the next keys.

use super::no_room::holding;
use super::{common, typed};

/// What is typed behind a save that the server refuses runs whole, when
/// the answer was there first, or is dropped whole.
#[test]
fn keys_behind_a_refused_save_run_whole_or_not_at_all() {
    // The keys, and the first line and the place when they run.
    let rows = [
        (":qa<CR>", "Xalpha", "1:1"),
        ("dd", "beta", "1:1"),
        (":s/X/b/<CR>", "balpha", "1:1"),
        ("ihey<Esc>", "heyXalpha", "1:3"),
        ("xu", "Xalpha", "1:1"),
    ];
    for row in rows {
        at_every_cut("E502", row);
    }
    // Each cut opens an editor, so these take one row.
    at_every_cut("E505", rows[2]);
    at_every_cut("E212", rows[2]);
}

fn at_every_cut(refusal: &str, (keys, line, place): (&str, &str, &str)) {
    let count = reovim_plugin_vim::notation::keys(keys).unwrap().len();
    let ran = (line.to_string(), place.to_string());
    let dropped = ("Xalpha".to_string(), "1:1".to_string());
    // The last: no answer before all of them are typed.
    for cut in 0..=count {
        let got = typed_behind_a_refusal(refusal, keys, cut);
        let right = got == ran || cut > 0 && got == dropped;
        assert!(right, "{refusal}, {keys} cut at {cut}: {got:?}");
    }
}

/// The first line and the cursor's place after `keys`, with the answer
/// to the save shown right before the key at `cut`.
fn typed_behind_a_refusal(
    refusal: &str,
    keys: &str,
    cut: usize,
) -> (String, String) {
    use std::fs::{self, Permissions, set_permissions};
    use std::os::unix::fs::PermissionsExt;
    let (rig, host, mut tui, editor) =
        holding("cuts", "alpha\nbeta\n", 1 << 20);
    let dir = rig.dir();
    common::completed(&host, &mut tui, "iX<Esc>");
    let mut save = ":w<CR>";
    match refusal {
        "E502" => {
            fs::remove_file(dir.join("a")).unwrap();
            fs::create_dir(dir.join("a")).unwrap();
        }
        "E505" => {
            set_permissions(dir.join("a"), Permissions::from_mode(0o444))
                .unwrap();
        }
        _ => {
            fs::create_dir(dir.join("no")).unwrap();
            set_permissions(dir.join("no"), Permissions::from_mode(0o555))
                .unwrap();
            save = ":w no/n<CR>";
        }
    }
    let sequence = reovim_rig::save_state(&host).map_or(0, |s| s.sequence);
    typed(&mut tui, save);
    let keys = reovim_plugin_vim::notation::keys(keys).unwrap();
    for (at, key) in keys.into_iter().enumerate() {
        if at == cut {
            reovim_rig::finish_write_since(&host, &mut tui, sequence);
            let row = tui.frame(80, 23).unwrap().status;
            assert!(row.contains(refusal), "{refusal}: {row}");
        }
        tui.key(key).unwrap();
    }
    reovim_rig::finish_write_since(&host, &mut tui, sequence);
    let row = tui.frame(80, 23).unwrap().status;
    let half = ["recording", "INSERT"].iter().any(|word| row.contains(word));
    assert!(!half, "{refusal}: {row}");
    let text = editor.text();
    // An operator that waits would take these lines.
    common::completed(&host, &mut tui, "j");
    assert_eq!(editor.text(), text, "{refusal}: {row}");
    let place = row.split_whitespace().find(|word| word.contains(':'));
    let line = text.lines().next().unwrap_or_default();
    (line.into(), place.unwrap_or_default().into())
}
