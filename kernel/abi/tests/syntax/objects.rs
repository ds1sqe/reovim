use super::tokens::{opened, replace};
use super::{Error, Rd, Rig, decode, encode, view};

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd, all: bool) {
    let languages = [
        ("rust", "rs"),
        ("c", "c"),
        ("lua", "lua"),
        ("python", "py"),
        ("markdown", "md"),
        ("markdown_inline", "md"),
        ("toml", "toml"),
        ("json", "json"),
        ("fipe", "fipe"),
        ("html", "html"),
        ("injections", "md"),
    ];
    overflow(rig, endpoint, source);
    for (stem, suffix) in languages {
        if !all && stem != "rust" {
            continue;
        }
        let language = if stem == "injections" { "markdown" } else { stem };
        let dir = super::root().join("kernel/abi/tests/syntax/corpus");
        let text =
            std::fs::read_to_string(dir.join(format!("{stem}.{suffix}")))
                .unwrap();
        let oracle =
            std::fs::read_to_string(dir.join(format!("{stem}.objects.tsv")))
                .unwrap();
        let expected: Vec<_> = oracle
            .lines()
            .map(|line| {
                let fields: Vec<_> = line.split('\t').collect();
                view::Object {
                    at: fields[0].parse().unwrap(),
                    len: fields[1].parse().unwrap(),
                    kind: fields[2].into(),
                }
            })
            .collect();
        replace(rig, source, "", &text);
        let h = opened(rig, endpoint, source, language);
        let len = text.len() as u64;
        ranges(rig, h, language, stem, &expected, len);
        assert_eq!(
            rig.exact(h, 4, &encode(&view::Range { from: 1, to: 0 })),
            Err(Error::Invalid)
        );
        rig.close(h);
        replace(rig, source, &text, "");
    }
}

fn ranges(
    rig: &Rig,
    h: super::Handle,
    language: &str,
    stem: &str,
    expected: &[view::Object],
    len: u64,
) {
    let mut ranges =
        vec![(0, len), (0, 0), (len, len), (3, 4), (len / 3, len / 2)];
    // Midpoints can fall between repeated captures of one whole object.
    ranges.extend(expected.iter().step_by(100).take(10).map(|object| {
        let at = object.at + object.len / 2;
        (at, at + 1)
    }));
    for (from, to) in ranges {
        let answer = rig.exact(h, 4, &encode(&view::Range { from, to }));
        if matches!(language, "fipe" | "markdown_inline") {
            assert_eq!(answer, Err(Error::Unsupported));
            continue;
        }
        let answer: view::Objects = decode(&answer.unwrap()).unwrap();
        assert_eq!(answer.generation, 1);
        let wanted: Vec<_> = expected
            .iter()
            .filter(|c| from != to && c.at < to && c.at + c.len > from)
            .cloned()
            .collect();
        assert_eq!(answer.items, wanted, "objects {stem} [{from},{to})");
    }
}

fn overflow(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "// a comment\n".repeat(4200);
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, "rust");
    assert_eq!(
        rig.exact(
            h,
            4,
            &encode(&view::Range { from: 0, to: text.len() as u64 })
        ),
        Err(Error::NoSpace)
    );
    rig.close(h);
    replace(rig, source, &text, "");
}
