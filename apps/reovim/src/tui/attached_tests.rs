//! Names of an attached editor beside servers with other roots.

use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::{Found, GONE, native};
use crate::local::Local;

/// `top/{here,other}` with files, and the names of a command line typed
/// in one of its directories to a server over another.
struct Place(PathBuf);

impl Place {
    fn new(test: &str) -> Self {
        let name = format!("reovim-names-{test}-{}", std::process::id());
        let top = std::env::temp_dir().join(name);
        for dir in ["here/sub", "other"] {
            std::fs::create_dir_all(top.join(dir)).unwrap();
        }
        for file in ["here/a", "here/x:y", "here/sub/b", "other/c", "other/a"] {
            std::fs::write(top.join(file), file).unwrap();
        }
        Self(top)
    }

    fn native(&self, name: &str) -> String {
        let path = self.0.join(name);
        path.to_str().unwrap().trim_end_matches('/').to_owned()
    }

    fn found(
        &self,
        root: &str,
        work: &str,
        name: &str,
    ) -> Result<Found, String> {
        let Ok((kernel, _modules)) = crate::server::boot(root, &[], None)
        else {
            panic!("the server did not boot")
        };
        let client = Local::client(&kernel, None).unwrap();
        let Ok(host) = crate::client::over(client) else { panic!("no host") };
        let files: Vec<_> = name.split_whitespace().map(Into::into).collect();
        let home = self.native("here");
        let work = if work == "gone" { work.into() } else { self.native(work) };
        let work = (work != "gone").then_some(work.as_str());
        Found::of(&host.own(), work, Some(&home), &files)
            .map_err(|fail| fail.to_string())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every form of a name typed in `here`, and what it is below `top`.
const FORMS: [(&str, &str); 12] = [
    ("a", "here/a"),
    ("./a", "here/a"),
    ("../other/c", "other/c"),
    ("~/a", "here/a"),
    (".", "here"),
    ("sub", "here/sub"),
    ("a:3", "here/a:3"),
    ("x:y", "here/x:y"),
    ("(sub/b:3.1-2)", "here/sub/b:3.1-2"),
    ("new", "here/new"),
    ("nodir/new", "here/nodir/new"),
    ("a sub/b", "here/a here/sub/b"),
];

#[test]
fn a_name_is_the_shells_whatever_the_servers_root() {
    let place = Place::new("forms");
    let top = place.native("");
    for (root, below) in
        [("/", format!("{}/", &top[1..])), (&top, String::new())]
    {
        for (typed, meant) in FORMS {
            let found = place.found(root, "here", typed).unwrap();
            let meant: Vec<_> = meant
                .split_whitespace()
                .map(|name| format!("{below}{name}"))
                .collect();
            assert_eq!(found.paths, meant, "{typed} over {root}");
            assert_eq!(found.dir, format!("{below}here"));
            assert_eq!(found.home, Some(format!("/{below}here")));
            assert!(found.told.is_empty(), "{:?}", found.told);
        }
        let absolute = place.native("other/c");
        let found = place.found(root, "here", &absolute).unwrap();
        assert_eq!(found.paths, [format!("{below}other/c")]);
    }
    // In the server's own directory, as most are started.
    let here = place.native("here");
    let found = place.found(&here, "here", "a new sub").unwrap();
    assert_eq!(found.paths, ["a", "new", "sub"]);
    assert_eq!((found.dir.as_str(), found.home), ("", Some("/".into())));
    assert_eq!(place.found(&here, "here", ".").unwrap().paths, [""]);
}

#[test]
fn a_name_the_server_does_not_see_is_said_or_refused() {
    let place = Place::new("unseen");
    let (root, a) = (place.native("other"), place.native("here/a"));
    let found = place.found(&root, "here", "a").unwrap();
    assert_eq!(found.paths, ["a"]);
    assert_eq!((found.dir.as_str(), found.home), ("", None));
    let said = format!("\"a\" is the server's own: it does not see {a}");
    assert_eq!(found.told, [said]);
    let found = place.found(&root, "here", "a:3").unwrap();
    assert_eq!(found.paths, ["a:3"], "the line is still read");

    for name in ["new", "sub/b", "c new", "../a"] {
        let fail = place.found(&root, "here", name).err();
        let last = name.rsplit(' ').next().unwrap();
        let native = place.native(match last {
            "../a" => "a",
            "new" => "here/new",
            _ => "here/sub/b",
        });
        let said = format!("{last}: the server does not see {native}");
        assert_eq!(fail, Some(said));
    }
    // With no name the next one typed is said to be the server's.
    let found = place.found(&root, "here", "").unwrap();
    let here = place.native("here");
    let said = format!("Names are the server's own: it does not see {here}");
    assert_eq!((found.paths.len(), found.told), (0, vec![said]));
}

/// `lhere` is `here`, and `here/lo` is `other/deep`: a system that opens
/// `lo/..` finds `other`.
fn linked(test: &str) -> Place {
    let place = Place::new(test);
    std::fs::create_dir(place.0.join("other/deep")).unwrap();
    for (to, name) in [("here", "lhere"), ("../other/deep", "here/lo")] {
        symlink(to, place.0.join(name)).unwrap();
    }
    symlink("../other/c", place.0.join("here/lc")).unwrap();
    place
}

#[test]
fn a_root_through_a_link_is_the_directory_it_is() {
    let place = linked("root");
    let below = |root: &str, name: &str| {
        let found = place.found(&place.native(root), "here", name).unwrap();
        assert!(found.told.is_empty(), "{root} {name}: {:?}", found.told);
        assert_eq!(found.dir, "", "{root}");
        found.paths
    };
    for root in ["here", "lhere"] {
        assert_eq!(below(root, "a new sub lc"), ["a", "new", "sub", "lc"]);
        for at in ["here", "lhere"] {
            let name = place.native(&format!("{at}/a"));
            assert_eq!(below(root, &name), ["a"], "{name} over {root}");
        }
    }
    // One link higher than the root.
    symlink(&place.0, place.0.join("up")).unwrap();
    assert_eq!(below("up/here", "a new"), ["a", "new"]);
}

/// A root typed with `..` after a link is what the system finds there,
/// and never the directory beside the link.
#[test]
fn a_root_that_climbs_is_the_directory_the_system_finds() {
    let place = linked("root-climb");
    let absolute = place.native("here/a");
    for root in ["other", "here/lo/..", "lhere/lo/..", "here/sub/../lo/.."] {
        let root = place.native(root);
        let found = |name: &str| place.found(&root, "here", name);
        for name in ["../other/a", "lo/../a"] {
            let paths = found(name).unwrap().paths;
            assert_eq!(paths, ["a"], "{name} over {root}");
        }
        assert_eq!(found("lo/../new").unwrap().paths, ["new"], "{root}");
        for name in [&absolute, "new", "../here/a"] {
            let said = found(name).err().unwrap_or_default();
            assert!(said.contains("does not see"), "{name} {root}: {said}");
        }
        let told = found("a").unwrap().told;
        assert!(told[0].starts_with("\"a\" is the server's"), "{told:?}");
    }
}

#[test]
fn a_climb_is_from_the_directory_a_link_leads_to() {
    let place = linked("climb");
    let top = place.native("");
    for (typed, meant) in [
        ("lo/../a", "other/a"),
        ("lo/../new", "other/new"),
        ("lo/../a:3", "other/a:3"),
        ("lo/../../here/a", "here/a"),
        ("sub/../a", "here/a"),
        ("../here/./lc", "here/lc"),
        ("~/lo/../a", "other/a"),
        ("lo/../a:3.1-2", "other/a:3.1-2"),
        ("`lo/../a:3`", "other/a:3"),
        ("lo/new", "here/lo/new"),
    ] {
        let found = place.found(&top, "here", typed).unwrap();
        assert_eq!(found.paths, [meant], "{typed}");
    }
    symlink("nowhere", place.0.join("here/broken")).unwrap();
    for typed in
        ["nodir/../a", "broken/../a", "broken/../new", "a/../a", "nodir/../a:3"]
    {
        let fail = place.found(&top, "here", typed).err();
        let said = format!("no directory before \"..\" in \"{typed}\"");
        assert_eq!(fail, Some(said));
    }
    // What the server's directory does not hold is not swapped for it.
    let here = place.native("here");
    let fail = place.found(&here, "here", "lo/../a").err();
    let a = place.native("other/a");
    let said = format!("lo/../a: the server does not see {a}");
    assert_eq!(fail, Some(said));
}

#[test]
fn a_native_name_has_no_dots_left() {
    let place = Place::new("dots");
    let here = place.native("here");
    let typed = |file| native(Some(&here), file, None).ok();
    assert_eq!(typed("./a"), Some(place.native("here/a")));
    assert_eq!(typed("sub/.//../a"), Some(place.native("here/a")));
    let top = "../".repeat(40);
    assert_eq!(typed(&format!("{top}a")), Some("/a".into()));
}

#[test]
fn names_that_are_the_servers_own_are_all_told() {
    let place = Place::new("both");
    std::fs::write(place.0.join("here/c"), "here/c").unwrap();
    let found = place.found(&place.native("other"), "here", "c a").unwrap();
    let (c, a) = (place.native("here/c"), place.native("here/a"));
    let said =
        format!("\"c\", \"a\" are the server's own: it does not see {c}, {a}");
    assert_eq!((found.paths.len(), found.told), (2, vec![said]));
}

#[test]
fn only_relative_names_need_a_working_directory() {
    let place = Place::new("gone");
    let (top, a) = (place.native(""), place.native("here/a"));
    for (typed, paths) in
        [("", vec![]), (&a, vec!["here/a"]), ("~/new", vec!["here/new"])]
    {
        let found = place.found(&top, "gone", typed).unwrap();
        assert_eq!(found.paths, paths, "{typed}");
        assert_eq!((found.dir.as_str(), found.told), ("", vec![GONE.into()]));
    }
    for typed in ["a", "../a", "."] {
        let fail = place.found(&top, "gone", typed).err();
        let said = format!("{typed}: the working directory is gone");
        assert_eq!(fail, Some(said));
    }
}

#[test]
fn a_host_in_front_is_this_one_or_refused() {
    let place = Place::new("host");
    let (work, a) = (place.native("here"), place.native("here/a"));
    let typed = |file: &str| {
        native(Some("/none"), file, Some(&work)).map_err(|e| e.to_string())
    };
    let own = reovim_host::dirs::host().unwrap();
    assert_eq!(typed(&format!("{own}:~/a:3")), Ok(format!("{a}:3")));
    assert_eq!(typed(&format!("({own}:{a}:3.1-2)")), Ok(format!("{a}:3.1-2")));
    symlink("../other", place.0.join("here/lo")).unwrap();
    std::fs::write(place.0.join("b"), "b").unwrap();
    let climbed = format!("{}:3", place.native("b"));
    assert_eq!(typed(&format!("{own}:~/lo/../b:3")), Ok(climbed));
    let said = "\"~/a:3\" is on the host no.such.host";
    assert_eq!(typed("no.such.host:~/a:3"), Err(said.into()));
}
