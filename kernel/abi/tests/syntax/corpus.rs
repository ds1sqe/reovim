use super::tokens::{expected, opened, replace, tokens};
use super::{Error, Handle, Rd, Rig, decode, encode, folds, indent, view};

pub fn journey(rig: &Rig, endpoint: Rd, source: Rd) {
    let dir = super::root().join("kernel/abi/tests/syntax/corpus");
    let manifest = std::fs::read_to_string(dir.join("fixtures.tsv")).unwrap();
    for record in manifest.lines() {
        let fields: Vec<_> = record.split('\t').collect();
        let (stem, language, file) = (fields[0], fields[1], fields[3]);
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        let read = |suffix| {
            std::fs::read_to_string(dir.join(format!("{stem}.{suffix}")))
                .unwrap()
        };
        replace(rig, source, "", &text);
        let h = opened(rig, endpoint, source, language);
        let actual = tokens(rig, h, 0, text.len() as u64).unwrap();
        assert_eq!(actual.generation, 1);
        assert_eq!(actual.items, expected(&read("tsv")), "tokens {stem}");
        spell(stem, &text, &actual.items, &read("spell.tsv"));
        languages(rig, h, stem, &read("languages.tsv"));
        let range = encode(&view::Range { from: 0, to: text.len() as u64 });
        let answer = rig.exact(h, 4, &range);
        if read("object-support.txt") == "absent\n" {
            assert_eq!(answer, Err(Error::Unsupported), "objects {stem}");
        } else {
            let actual: view::Objects = decode(&answer.unwrap()).unwrap();
            let wanted = objects(&read("objects.tsv"));
            assert_eq!(actual.generation, 1);
            assert_eq!(actual.items, wanted, "objects {stem}");
        }
        let answer = rig.exact(h, 5, &range);
        if read("fold-support.txt") == "absent\n" {
            assert_eq!(answer, Err(Error::Unsupported), "folds {stem}");
        } else {
            let actual: view::Folds = decode(&answer.unwrap()).unwrap();
            let wanted = candidates(&read("folds.tsv"));
            assert_eq!(actual.generation, 1);
            assert_eq!(actual.items, wanted, "folds {stem}");
            folds::levels(&text, &actual.items, &read("fold-levels.tsv"));
        }
        for line in read("indents.tsv").lines() {
            indent::check_line(rig, h, stem, line);
        }
        rig.close(h);
        replace(rig, source, &text, "");
        println!("corpus {stem}: all query outputs match nvim");
    }
}

fn languages(rig: &Rig, h: Handle, stem: &str, oracle: &str) {
    for line in oracle.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let from: u64 = fields[0].parse().unwrap();
        let to: u64 = fields[1].parse().unwrap();
        for at in from..to {
            let actual: view::Language =
                decode(&rig.exact(h, 3, &encode(&at)).unwrap()).unwrap();
            assert_eq!(actual.generation, 1);
            assert_eq!(actual.name, fields[2], "language {stem} byte={at}");
        }
    }
}

fn spell(stem: &str, text: &str, captures: &[view::Capture], oracle: &str) {
    for line in oracle.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let at: u64 = fields[0].parse().unwrap();
        let len: u64 = fields[1].parse().unwrap();
        let from = usize::try_from(at).unwrap();
        let to = usize::try_from(at + len).unwrap();
        assert_eq!(&text[from..to], fields[2]);
        for (column, kind) in [(3, "spell"), (4, "nospell")] {
            let actual = covered(captures, kind, at, len);
            assert_eq!(
                actual,
                fields[column] == "1",
                "{stem} word={} {kind}",
                fields[2]
            );
        }
    }
}

fn objects(oracle: &str) -> Vec<view::Object> {
    oracle
        .lines()
        .map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            view::Object {
                at: fields[0].parse().unwrap(),
                len: fields[1].parse().unwrap(),
                kind: fields[2].into(),
            }
        })
        .collect()
}

fn candidates(oracle: &str) -> Vec<view::Fold> {
    oracle
        .lines()
        .map(|line| {
            let (at, len) = line.split_once('\t').unwrap();
            view::Fold { at: at.parse().unwrap(), len: len.parse().unwrap() }
        })
        .collect()
}

fn covered(captures: &[view::Capture], kind: &str, at: u64, len: u64) -> bool {
    captures.iter().any(|capture| {
        capture.kind == kind
            && capture.at <= at
            && capture.at + capture.len >= at + len
    })
}
