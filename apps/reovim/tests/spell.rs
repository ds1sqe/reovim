//! The linked Spell Module through the current typed CLI path.

mod common;

use common::Server;

const AFF: &[u8] = b"SET UTF-8\nTRY abcdefghijklmnopqrstuvwxyz\n\
    SFX G Y 1\nSFX G 0 ing .\n";
const DIC: &[u8] = b"2\nreceive\nplay/G\n";

#[test]
fn typed_cli_loads_a_source_dictionary_and_checks_words() {
    let server = Server::start("spell-typed-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_open\n",
            "spell.spell_open.load (spell.spell_open.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic)"
        ),
    ]);
    server.rd("/module/spell/en");
    let checked = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "[spell.check (spell.at /module/spell/en) ",
            "\"receive\", ",
            "spell.check (spell.at /module/spell/en) \"recieve\", ",
            "spell.check (spell.at /module/spell/en) \"playing\"]"
        ),
    ]);
    assert_eq!(checked, "[True, False, True]");
    let suggested = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "result = spell.suggest (spell.at /module/spell/en) \"recieve\"\n",
            "filter (item => item == \"receive\") result.items"
        ),
    ]);
    assert_eq!(suggested, r#"["receive"]"#);
}

#[test]
fn typed_cli_loads_personal_source_without_changing_its_bytes() {
    let server = Server::start("spell-personal-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    let personal =
        b"# personal words\r\ncustomword\r\nExactWord/=\r\nreceive/!\r\n";
    server.file("personal.add", personal);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_personal\n",
            "spell.spell_personal.load ",
            "(spell.spell_personal.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic) ",
            "(resource /module/fs/root/personal.add)"
        ),
    ]);
    let checked = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "[spell.check (spell.at /module/spell/en) \"customword\", ",
            "spell.check (spell.at /module/spell/en) \"unknownwordzz\", ",
            "spell.check (spell.at /module/spell/en) \"ExactWord\", ",
            "spell.check (spell.at /module/spell/en) \"exactword\", ",
            "spell.check (spell.at /module/spell/en) \"receive\", ",
            "spell.check (spell.at /module/spell/en) \"playing\"]"
        ),
    ]);
    assert_eq!(checked, "[True, False, True, False, False, True]");
    let suggested = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "spell.suggest (spell.at /module/spell/en) \"recieve\""
        ),
    ]);
    assert!(!suggested.split('"').any(|item| item == "receive"), "{suggested}");
    assert_eq!(server.disk("personal.add"), personal);
}

#[test]
fn typed_cli_queries_personal_region_classifications() {
    let server = Server::start("spell-query-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    let personal = b"/regions=usca\nregionalword/1\nrareword/?\n";
    server.file("personal.add", personal);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_personal\n",
            "spell.spell_personal.load ",
            "(spell.spell_personal.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic) ",
            "(resource /module/fs/root/personal.add)"
        ),
    ]);
    let classified = server.line(&[
        "-c",
        concat!(
            "use spell.spell_query\n",
            "local = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) ",
            "\"regionalword\" \"ca\"\n",
            "rare = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) ",
            "\"rareword\" \"us\"\n",
            "[local.kind, rare.kind]"
        ),
    ]);
    assert_eq!(classified, "[\"local\", \"rare\"]");
    let known = server.line(&[
        "-c",
        concat!(
            "use spell.spell_query\n",
            "local = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) ",
            "\"regionalword\" \"ca\"\n",
            "rare = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) ",
            "\"rareword\" \"us\"\n",
            "[local.region_known, rare.region_known]"
        ),
    ]);
    assert_eq!(known, "[True, True]");
    let invalid = server.ran(&[
        "-c",
        concat!(
            "use spell.spell_query\n",
            "spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) ",
            "\"regionalword\" \"US\""
        ),
    ]);
    assert!(invalid.is_err());
    let old = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "spell.check (spell.at /module/spell/en) \"regionalword\""
        ),
    ]);
    assert_eq!(old, "True");
    assert_eq!(server.disk("personal.add"), personal);
}

#[test]
fn typed_cli_reads_owned_personal_directive_warning() {
    let server = Server::start("spell-warning-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    let personal = b"# comment\r\n/mystery=thing\r\nwordquux\r\n";
    server.file("personal.add", personal);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_personal\n",
            "spell.spell_personal.load ",
            "(spell.spell_personal.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic) ",
            "(resource /module/fs/root/personal.add)"
        ),
    ]);
    let query = concat!(
        "use spell.spell_format\n",
        "report = spell.spell_format.warnings ",
        "(spell.spell_format.at /module/spell/en) 0\n"
    );
    let lines = server.line(&[
        "-c",
        &format!("{query}map (warning => warning.line) report.items"),
    ]);
    assert_eq!(lines, "[2]");
    let codes = server.line(&[
        "-c",
        &format!("{query}map (warning => warning.code) report.items"),
    ]);
    assert_eq!(codes, "[\"ignored-directive\"]");
    let next = server.line(&["-c", &format!("{query}report.next")]);
    assert_eq!(next, "0");
    let checked = server.line(&[
        "-c",
        "use spell.spell\nspell.check (spell.at /module/spell/en) \"wordquux\"",
    ]);
    assert_eq!(checked, "True");
    assert_eq!(server.disk("personal.add"), personal);
}

#[test]
fn typed_cli_preserves_explicit_personal_form_precedence() {
    let server = Server::start("spell-classifier-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    let source = b"l'Word/=\ndotquux\ndotquux./!\nrarebase\nrarebase./?\n\
        nearest/!\nnearest.\n";
    server.file("personal.add", source);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_personal\n",
            "spell.spell_personal.load ",
            "(spell.spell_personal.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic) ",
            "(resource /module/fs/root/personal.add)"
        ),
    ]);
    let checked = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "[spell.check (spell.at /module/spell/en) \"l'Word\", ",
            "spell.check (spell.at /module/spell/en) \"L'WORD\", ",
            "spell.check (spell.at /module/spell/en) \"dotquux.\", ",
            "spell.check (spell.at /module/spell/en) \"nearest..\"]"
        ),
    ]);
    assert_eq!(checked, "[True, False, False, True]");
    let kind = server.line(&[
        "-c",
        concat!(
            "use spell.spell_query\n",
            "result = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"rarebase.\" \"\"\n",
            "result.kind"
        ),
    ]);
    assert_eq!(kind, "rare");
    assert_eq!(server.disk("personal.add"), source);
}

#[test]
fn typed_cli_personal_case_uses_declared_forms() {
    let server = Server::start("spell-case-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    let source = "/regions=usca\nanchorquux\nflorb1\n★florb\n\
        ıflorb\nrare1rare/?\nexactword/=?1\n"
        .as_bytes();
    server.file("personal.add", source);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_personal\n",
            "spell.spell_personal.load ",
            "(spell.spell_personal.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic) ",
            "(resource /module/fs/root/personal.add)"
        ),
    ]);
    let checked = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "[spell.check (spell.at /module/spell/en) \"FLORB1\", ",
            "spell.check (spell.at /module/spell/en) \"★Florb\", ",
            "spell.check (spell.at /module/spell/en) \"IFLORB\", ",
            "spell.check (spell.at /module/spell/en) \"anchorquux\", ",
            "spell.check (spell.at /module/spell/en) \"neverknownquux\"]"
        ),
    ]);
    assert_eq!(checked, "[False, True, False, True, False]");
    let kinds = server.line(&[
        "-c",
        concat!(
            "use spell.spell_query\n",
            "rare = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"rare1rare\" \"us\"\n",
            "invalid = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"RARE1RARE\" \"us\"\n",
            "exact = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"EXACTWORD\" \"ca\"\n",
            "us = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"exactword\" \"us\"\n",
            "ca = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"exactword\" \"ca\"\n",
            "[rare.kind, invalid.kind, exact.kind, us.kind, ca.kind]"
        ),
    ]);
    assert_eq!(kinds, "[\"rare\", \"bad\", \"bad\", \"good\", \"local\"]");
    assert_eq!(server.disk("personal.add"), source);
}

#[test]
fn typed_cli_recovers_exact_trailing_backslash_suggestion() {
    let server = Server::start("spell-literal-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    let source = b"anchorquux\ntrail\\/=\n";
    server.file("personal.add", source);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_personal\n",
            "spell.spell_personal.load ",
            "(spell.spell_personal.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic) ",
            "(resource /module/fs/root/personal.add)"
        ),
    ]);
    let checked = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "[spell.check (spell.at /module/spell/en) \"trail\\\\\", ",
            "spell.check (spell.at /module/spell/en) \"TRAIL\\\\\", ",
            "spell.check (spell.at /module/spell/en) \"neverknownquux\"]"
        ),
    ]);
    assert_eq!(checked, "[True, False, False]");
    let kind = server.line(&[
        "-c",
        concat!(
            "use spell.spell_query\n",
            "result = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"TRAIL\\\\\" \"\"\n",
            "result.kind"
        ),
    ]);
    assert_eq!(kind, "bad");
    let matches = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "result = spell.suggest ",
            "(spell.at /module/spell/en) \"TRALI\\\\\"\n",
            "map (item => item == \"trail\\\\\") result.items"
        ),
    ]);
    assert!(
        matches
            .trim_matches(['[', ']'])
            .split(", ")
            .any(|value| value == "True"),
        "{matches}"
    );
    assert_eq!(server.disk("personal.add"), source);
}

#[test]
fn typed_cli_personal_exact_and_folded_passes_stay_distinct() {
    let server = Server::start("spell-pass-cli");
    server.file("en.aff", AFF);
    server.file("en.dic", DIC);
    let source = b"anchorquux\nflorb/!\nflorb/=\nlanequux\nlanequux/=!\n\
        rarequux\nrarequux/=?\n";
    server.file("personal.add", source);
    server.line(&[
        "-c",
        concat!(
            "use spell.spell_personal\n",
            "spell.spell_personal.load ",
            "(spell.spell_personal.at /module/spell/open) ",
            "\"en\" (resource /module/fs/root/en.aff) ",
            "(resource /module/fs/root/en.dic) ",
            "(resource /module/fs/root/personal.add)"
        ),
    ]);
    let checked = server.line(&[
        "-c",
        concat!(
            "use spell.spell\n",
            "[spell.check (spell.at /module/spell/en) \"florb\", ",
            "spell.check (spell.at /module/spell/en) \"Florb\", ",
            "spell.check (spell.at /module/spell/en) \"lanequux\", ",
            "spell.check (spell.at /module/spell/en) \"Lanequux\", ",
            "spell.check (spell.at /module/spell/en) \"rarequux\", ",
            "spell.check (spell.at /module/spell/en) \"Rarequux\", ",
            "spell.check (spell.at /module/spell/en) \"anchorquux\"]"
        ),
    ]);
    assert_eq!(checked, "[False, False, False, True, True, True, True]");
    let kinds = server.line(&[
        "-c",
        concat!(
            "use spell.spell_query\n",
            "f = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"florb\" \"\"\n",
            "l = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"lanequux\" \"\"\n",
            "lt = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"Lanequux\" \"\"\n",
            "r = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"rarequux\" \"\"\n",
            "rt = spell.spell_query.classify ",
            "(spell.spell_query.at /module/spell/en) \"Rarequux\" \"\"\n",
            "[f.kind, l.kind, lt.kind, r.kind, rt.kind]"
        ),
    ]);
    assert_eq!(kinds, "[\"bad\", \"bad\", \"good\", \"rare\", \"good\"]");
    assert_eq!(server.disk("personal.add"), source);
}
