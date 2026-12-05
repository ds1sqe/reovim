//! Real Fs Source leases through the public Spell declarations.

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;

use reovim_client::{Calls, Host, HostCalls, Rd, Rights};
use reovim_kernel_interface::{
    Booted, Driver, DriverId, Error, Flags, Hash, Module, Reply, part,
};
use reovim_module_spell::boot;
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, source2, walk::ROOT};
use reovim_spell_api::{
    spell, spell_format, spell_open, spell_personal, spell_query,
};

const AFF: &[u8] = b"SET UTF-8\nTRY abcdefghijklmnopqrstuvwxyz\n\
    SFX G Y 1\nSFX G 0 ing .\n";
const TAB_AFF: &[u8] = b"SET\tUTF-8\nTRY abcdefghijklmnopqrstuvwxyz\n\
    SFX G Y 1\nSFX G 0 ing .\n";
const DIC: &[u8] = b"2\nreceive\nplay/G\n";

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    open: Rd,
}

impl Scene {
    fn new(name: &str) -> Self {
        let rig = Rig::new(name);
        let host = Rc::new(Host::over(rig.client(), || 1));
        let linked = boot("");
        host.load("spell", linked.module, linked.drivers).unwrap();
        let open =
            cell::resolve(&host.own(), ROOT, "/self/spell/open").unwrap();
        Self { rig, host, open }
    }

    fn calls(&self) -> HostCalls<'_> {
        self.host.own()
    }

    fn file(&self, name: &str, bytes: &[u8]) -> Rd {
        self.rig.file(name, bytes);
        cell::resolve(&self.calls(), ROOT, &format!("/module/fs/root/{name}"))
            .unwrap()
    }

    fn load(&self, lang: &str, aff: Rd, dic: Rd) -> Result<Rd, Error> {
        let h = self.calls().open(self.open, Rights::WRITE)?;
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let result = spell_open::Call(&mut ctx, h).load(spell_open::Load {
            lang: lang.into(),
            aff,
            dic,
        });
        let _ = ops::close(&self.calls(), h);
        result
    }

    fn load_personal(
        &self,
        lang: &str,
        aff: Rd,
        dic: Rd,
        personal: Rd,
    ) -> Result<Rd, Error> {
        let h = self.calls().open(self.open, Rights::WRITE)?;
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let result =
            spell_personal::Call(&mut ctx, h).load(spell_personal::Load {
                lang: lang.into(),
                aff,
                dic,
                personal,
            });
        let _ = ops::close(&self.calls(), h);
        result
    }

    fn check(&self, rd: Rd, word: &str) -> Result<bool, Error> {
        let h = self.calls().open(rd, Rights::READ)?;
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let result = spell::Call(&mut ctx, h).check(word.into());
        let _ = ops::close(&self.calls(), h);
        result
    }

    fn warnings(
        &self,
        rd: Rd,
        first: u64,
    ) -> Result<spell_format::Warnings, Error> {
        let h = self.calls().open(rd, Rights::READ)?;
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let result = spell_format::Call(&mut ctx, h).warnings(first);
        let _ = ops::close(&self.calls(), h);
        result
    }

    fn classify(
        &self,
        rd: Rd,
        word: &str,
        region: &str,
    ) -> Result<spell_query::Classified, Error> {
        let h = self.calls().open(rd, Rights::READ)?;
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let result =
            spell_query::Call(&mut ctx, h).classify(spell_query::Query {
                word: word.into(),
                region: region.into(),
            });
        let _ = ops::close(&self.calls(), h);
        result
    }

    fn regional_suggest(
        &self,
        rd: Rd,
        word: &str,
        region: &str,
    ) -> Result<spell_query::QuerySuggestions, Error> {
        let h = self.calls().open(rd, Rights::READ)?;
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let result =
            spell_query::Call(&mut ctx, h).suggest(spell_query::Query {
                word: word.into(),
                region: region.into(),
            });
        let _ = ops::close(&self.calls(), h);
        result
    }

    fn suggest(&self, rd: Rd, word: &str) -> Result<spell::Suggestions, Error> {
        let h = self.calls().open(rd, Rights::READ)?;
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let result = spell::Call(&mut ctx, h).suggest(word.into());
        let _ = ops::close(&self.calls(), h);
        result
    }
}

#[test]
fn a_real_affix_and_correction_reach_the_loaded_language() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-meaning"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let rd = scene.load("en", aff, dic).unwrap();
    assert_eq!(scene.check(rd, "receive"), Ok(true));
    assert_eq!(scene.check(rd, "recieve"), Ok(false));
    assert_eq!(scene.check(rd, "playing"), Ok(true));
    let suggested = scene.suggest(rd, "recieve").unwrap();
    assert!(suggested.items.iter().any(|s| s == "receive"));
    assert!(!suggested.truncated);
    assert_eq!(scene.check(rd, &"x".repeat(360)), Ok(false));
    assert_eq!(scene.check(rd, &"x".repeat(361)), Err(Error::Invalid));
    assert_eq!(scene.check(rd, &"é".repeat(180)), Ok(false));
    assert_eq!(scene.check(rd, &"é".repeat(181)), Err(Error::Invalid));
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn locale_name_and_tabbed_encoding_load_the_same_rules() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-locale-tab"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en_US.aff", TAB_AFF);
    let dic = scene.file("en_US.dic", DIC);
    let rd = scene.load("en_US", aff, dic).unwrap();
    assert_eq!(scene.check(rd, "playing"), Ok(true));
    assert_eq!(
        cell::resolve(&scene.calls(), ROOT, "/self/spell/en_US"),
        Ok(rd)
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn source_failures_do_not_publish_a_partial_language() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-source-failures"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let bad = scene.file("bad.dic", b"\xff");
    assert_eq!(scene.load("en", aff, bad), Err(Error::Invalid));
    assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    let dic = scene.file("en.dic", DIC);
    let rd = scene.load("en", aff, dic).unwrap();
    assert_eq!(scene.check(rd, "playing"), Ok(true));
    assert_eq!(scene.load("en", aff, dic), Err(Error::Busy));
    assert_eq!(scene.load("../other", aff, dic), Err(Error::Invalid));
    assert_eq!(scene.load("nl", scene.open, dic), Err(Error::Unsupported));
    let legacy = scene.file("legacy.aff", b"SET ISO8859-1\n");
    assert_eq!(scene.load("nl", legacy, dic), Err(Error::Unsupported));
    let oversized = scene.file("large.aff", &vec![b'a'; (1 << 20) + 1]);
    for _ in 0..64 {
        assert_eq!(scene.load("nl", oversized, dic), Err(Error::NoSpace));
    }
    assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/nl").is_err());
    assert!(scene.load("nl", aff, dic).is_ok());
    let large_dic = scene.file("large.dic", &vec![b'a'; (8 << 20) + 1]);
    assert_eq!(scene.load("nl_NL", aff, large_dic), Err(Error::NoSpace));
    assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/nl_NL").is_err());
    assert!(scene.load("nl_NL", aff, dic).is_ok());
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[derive(Default)]
struct ChangedAtFence {
    home: Cell<Option<Rd>>,
    closed: Cell<usize>,
}

impl Module for ChangedAtFence {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let file = ctx.register(DriverId(0), home, Some("file"))?;
        ctx.report(file, Flags::READ, &[source2::decl()])?;
        self.home.set(Some(home));
        Ok(())
    }
}

impl source2::Api for ChangedAtFence {
    fn lease(&self, ctx: &dyn Calls, _: Rd) -> Result<source2::Lease, Error> {
        let home = self.home.get().ok_or(Error::Gone)?;
        let over = ctx.register(DriverId(0), home, None)?;
        ctx.report(over, Flags::READ, &[])?;
        Ok(source2::Lease { over, length: AFF.len() as u64 })
    }
}

impl Driver for ChangedAtFence {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        _: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if at == AFF.len() as u64 && len == 0 {
            Reply::err(Error::Stale)
        } else {
            Reply::ok(part(AFF, at, len))
        }
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != source2::hash() {
            return Reply::err(Error::Unsupported);
        }
        source2::dispatch(self, ctx, Rd(h), method, input).into()
    }

    fn close(&self, _: &dyn Calls, _: u64) -> Reply<()> {
        self.closed.set(self.closed.get() + 1);
        Reply::ok(())
    }
}

#[test]
fn a_source_changed_at_the_final_read_refuses_and_releases_handles() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-final-source-stale"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let trap = Rc::new(ChangedAtFence::default());
    let linked = Booted { module: trap.clone(), drivers: vec![trap.clone()] };
    scene.host.load("trap", linked.module, linked.drivers).unwrap();
    let aff = cell::resolve(&scene.calls(), ROOT, "/self/trap/file").unwrap();
    let dic = scene.file("en.dic", DIC);
    assert_eq!(scene.load("en", aff, dic), Err(Error::Stale));
    assert_eq!(trap.closed.get(), 2);
    assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    let stable = scene.file("stable.aff", AFF);
    assert!(scene.load("en", stable, dic).is_ok());
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn real_personal_source_layers_case_bad_and_suggestions() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-personal"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"/encoding=utf-8\n# retained\n\nnewword\n\
        Titleword\nMiXeDword\nExactWord/=\nrareword/?\n\
        receive/!\ndupeword/!\ndupeword\notherword\notherword/!\n";
    let personal = scene.file("en.utf-8.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "newword"), Ok(true));
    assert_eq!(scene.check(rd, "Newword"), Ok(true));
    assert_eq!(scene.check(rd, "NEWWORD"), Ok(true));
    assert_eq!(scene.check(rd, "titleword"), Ok(false));
    assert_eq!(scene.check(rd, "Titleword"), Ok(true));
    assert_eq!(scene.check(rd, "MIXEDWORD"), Ok(true));
    assert_eq!(scene.check(rd, "exactword"), Ok(false));
    assert_eq!(scene.check(rd, "ExactWord"), Ok(true));
    assert_eq!(scene.check(rd, "EXACTWORD"), Ok(false));
    assert_eq!(scene.check(rd, "rareword"), Ok(true));
    assert_eq!(scene.check(rd, "receive"), Ok(false));
    assert_eq!(scene.check(rd, "Receive"), Ok(false));
    assert_eq!(scene.check(rd, "RECEIVE"), Ok(false));
    assert_eq!(scene.check(rd, "dupeword"), Ok(true));
    assert_eq!(scene.check(rd, "otherword"), Ok(true));
    assert!(
        scene
            .suggest(rd, "newwrod")
            .unwrap()
            .items
            .iter()
            .any(|word| word == "newword")
    );
    assert!(
        scene
            .suggest(rd, "newwrd")
            .unwrap()
            .items
            .iter()
            .any(|word| word == "newword")
    );
    let suggestions = scene.suggest(rd, "recieve").unwrap();
    assert!(!suggestions.items.iter().any(|word| word == "receive"));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("en.utf-8.add")).unwrap(),
        source
    );
    assert_eq!(scene.load("en", aff, dic), Err(Error::Busy));
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_syntax_failures_leave_the_name_available() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-personal-invalid"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (name, data, error) in [
        ("bad-utf.add", &b"\xff"[..], Error::Invalid),
        ("bad-flag.add", &b"word/$\n"[..], Error::Invalid),
        ("region.add", &b"word/1\n"[..], Error::Invalid),
        ("header.add", &b"/regions=usc\n"[..], Error::Invalid),
        ("slash.add", &b"foo/bar/!\n"[..], Error::Unsupported),
        ("bom.add", &b"\xef\xbb\xbfword\n"[..], Error::Unsupported),
        ("encoding.add", &b"/encoding=latin1\n"[..], Error::Unsupported),
    ] {
        let personal = scene.file(name, data);
        assert_eq!(scene.load_personal("en", aff, dic, personal), Err(error));
        assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    }
    let long_word = scene.file("long-word.add", &vec![b'a'; 361]);
    assert_eq!(
        scene.load_personal("en", aff, dic, long_word),
        Err(Error::NoSpace)
    );
    assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    let oversized = scene.file("large.add", &vec![b'a'; (1 << 20) + 1]);
    assert_eq!(
        scene.load_personal("en", aff, dic, oversized),
        Err(Error::NoSpace)
    );
    let stable = scene.file("stable.add", b"newword\n");
    let rd = scene.load_personal("en", aff, dic, stable).unwrap();
    assert_eq!(scene.check(rd, "newword"), Ok(true));
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn exact_personal_bad_preserves_other_base_case_forms() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-personal-exact"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", b"1\nreceive\n");
    let personal = scene.file("exact.add", b"receive/=!\n");
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "receive"), Ok(false));
    assert_eq!(scene.check(rd, "Receive"), Ok(true));
    assert_eq!(scene.check(rd, "RECEIVE"), Ok(true));
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_bad_overrides_known_base_mixed_case_forms() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-personal-bad-case"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", b"1\nMiXeDword\n");
    let base = scene.load("base", aff, dic).unwrap();
    assert_eq!(scene.check(base, "MiXeDword"), Ok(true));
    assert_eq!(scene.check(base, "MIXEDWORD"), Ok(true));
    let personal = scene.file("bad.add", b"MiXeDword/!\n");
    let rd = scene.load_personal("custom", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "MiXeDword"), Ok(false));
    assert_eq!(scene.check(rd, "MIXEDWORD"), Ok(false));
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn changed_personal_source_refuses_then_stable_source_recovers() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-personal-stale"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let trap = Rc::new(ChangedAtFence::default());
    let linked = Booted { module: trap.clone(), drivers: vec![trap.clone()] };
    scene.host.load("trap", linked.module, linked.drivers).unwrap();
    let personal =
        cell::resolve(&scene.calls(), ROOT, "/self/trap/file").unwrap();
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    assert_eq!(
        scene.load_personal("en", aff, dic, personal),
        Err(Error::Stale)
    );
    assert_eq!(trap.closed.get(), 2);
    assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    let stable = scene.file("stable.add", b"newword\n");
    let rd = scene.load_personal("en", aff, dic, stable).unwrap();
    assert_eq!(scene.check(rd, "newword"), Ok(true));
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_unicode_case_forms_match_neovim() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-personal-case"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let personal = scene.file(
        "case.add",
        "MiXeDquux\nÉlanquux\niPhonequux\nStraßequux\nᾀquux\nExactMiXeD/=\n"
            .as_bytes(),
    );
    let baseline = scene.load("base", aff, dic).unwrap();
    let rd = scene.load_personal("custom", aff, dic, personal).unwrap();
    let expected = vec![
        ("MiXeDquux", true),
        ("MIXEDQUUX", true),
        ("mixedquux", false),
        ("Élanquux", true),
        ("ÉLANQUUX", true),
        ("élanquux", false),
        ("iPhonequux", true),
        ("IPHONEQUUX", true),
        ("iphonequux", false),
        ("Straßequux", true),
        ("STRASSEQUUX", false),
        ("STRAẞEQUUX", false),
        ("STRAßEQUUX", false),
        ("ᾀquux", true),
        ("ᾈQUUX", false),
        ("ἈΙQUUX", false),
        ("ExactMiXeD", true),
        ("EXACTMIXED", false),
        ("exactmixed", false),
    ];
    let actual: Vec<_> = expected
        .iter()
        .map(|(word, _)| {
            (*word, scene.check(baseline, word), scene.check(rd, word))
        })
        .collect();
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(word, value)| (word, Ok(false), Ok(value)))
        .collect();
    assert_eq!(actual, expected);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_uncased_word_positions_reject_invalid_capitals() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-case-uncased"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = "anchorquux\na1\na1b\nflorb1\nfl漢orb\nflorb漢\n\
        1florb\n漢florb\n\u{301}florb\n\u{e000}florb\n";
    let personal = scene.file("case.add", source.as_bytes());
    let rd = scene.load_personal("custom", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "anchorquux"), Ok(true));
    assert_eq!(scene.check(rd, "neverknownquux"), Ok(false));
    let expected = [
        ("a1", true),
        ("A1", true),
        ("a1b", true),
        ("A1b", true),
        ("A1B", false),
        ("florb1", true),
        ("Florb1", true),
        ("FLORB1", false),
        ("fl漢orb", true),
        ("Fl漢orb", true),
        ("FL漢ORB", false),
        ("florb漢", true),
        ("Florb漢", true),
        ("FLORB漢", false),
        ("1florb", true),
        ("1Florb", false),
        ("1FLORB", false),
        ("漢florb", true),
        ("漢Florb", false),
        ("漢FLORB", false),
        ("\u{301}florb", true),
        ("\u{301}Florb", false),
        ("\u{301}FLORB", false),
        ("\u{e000}florb", true),
        ("\u{e000}Florb", false),
        ("\u{e000}FLORB", false),
    ];
    let actual: Vec<_> = expected
        .iter()
        .map(|(word, _)| (*word, scene.check(rd, word)))
        .collect();
    let expected: Vec<_> =
        expected.into_iter().map(|(word, value)| (word, Ok(value))).collect();
    assert_eq!(
        std::fs::read(scene.rig.dir().join("case.add")).unwrap(),
        source.as_bytes()
    );
    assert_eq!(actual, expected);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_title_skips_punctuation_clusters() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-case-prefix"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = "anchorquux\n★florb\n😀florb\n’florb\n-\u{301}florb\n\
        a\u{301}florb\n";
    let personal = scene.file("case.add", source.as_bytes());
    let rd = scene.load_personal("custom", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "anchorquux"), Ok(true));
    assert_eq!(scene.check(rd, "florb"), Ok(false));
    let expected = [
        "★florb",
        "★Florb",
        "★FLORB",
        "😀florb",
        "😀Florb",
        "😀FLORB",
        "’florb",
        "’Florb",
        "’FLORB",
        "-\u{301}florb",
        "-\u{301}Florb",
        "-\u{301}FLORB",
        "a\u{301}florb",
        "A\u{301}florb",
        "A\u{301}FLORB",
    ];
    let actual: Vec<_> =
        expected.iter().map(|word| (*word, scene.check(rd, word))).collect();
    let expected: Vec<_> =
        expected.into_iter().map(|word| (word, Ok(true))).collect();
    assert_eq!(
        std::fs::read(scene.rig.dir().join("case.add")).unwrap(),
        source.as_bytes()
    );
    assert_eq!(actual, expected);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_dotless_i_aliases_require_folded_identity() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-case-fold"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = "anchorquux\nıflorb\n";
    let personal = scene.file("case.add", source.as_bytes());
    let rd = scene.load_personal("custom", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "anchorquux"), Ok(true));
    let expected = [
        ("ıflorb", true),
        ("Iflorb", false),
        ("IFLORB", false),
        ("iflorb", false),
        ("İflorb", false),
    ];
    let actual: Vec<_> = expected
        .iter()
        .map(|(word, _)| (*word, scene.check(rd, word)))
        .collect();
    let expected: Vec<_> =
        expected.into_iter().map(|(word, value)| (word, Ok(value))).collect();
    assert_eq!(
        std::fs::read(scene.rig.dir().join("case.add")).unwrap(),
        source.as_bytes()
    );
    assert_eq!(actual, expected);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_source_case_does_not_invent_other_keepcase_forms() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-case-source"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let cases = [("title", "A1b"), ("mixed", "a1B"), ("upper", "A1B")];
    for (lang, source) in cases {
        let bytes = format!("anchorquux\n{source}\n");
        let file = format!("{lang}.add");
        let personal = scene.file(&file, bytes.as_bytes());
        let rd = scene.load_personal(lang, aff, dic, personal).unwrap();
        let actual: Vec<_> = ["a1b", "A1b", "a1B", "A1B"]
            .into_iter()
            .map(|word| (word, scene.check(rd, word)))
            .collect();
        let expected: Vec<_> = ["a1b", "A1b", "a1B", "A1B"]
            .into_iter()
            .map(|word| (word, Ok(word == source)))
            .collect();
        assert_eq!(actual, expected, "source {source}");
        assert_eq!(
            std::fs::read(scene.rig.dir().join(file)).unwrap(),
            bytes.as_bytes()
        );
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_case_eligibility_applies_to_bad_rare_and_exact_metadata() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-case-flags"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", b"SET UTF-8\nKEEPCASE K\n");
    let dic = scene.file("en.dic", b"1\nBAD1BAD/K\n");
    let base = scene.load("base", aff, dic).unwrap();
    assert_eq!(scene.check(base, "BAD1BAD"), Ok(true));
    let source = b"/regions=usca\nbad1bad/!\nrare1rare/?\nexactword/=?1\n";
    let personal = scene.file("flags.add", source);
    let rd = scene.load_personal("custom", aff, dic, personal).unwrap();
    let expected = [
        ("bad1bad", "us", "bad"),
        ("BAD1BAD", "us", "good"),
        ("rare1rare", "us", "rare"),
        ("Rare1rare", "us", "rare"),
        ("RARE1RARE", "us", "bad"),
        ("exactword", "us", "good"),
        ("exactword", "ca", "local"),
        ("Exactword", "us", "bad"),
        ("EXACTWORD", "us", "bad"),
    ];
    let actual: Vec<_> = expected
        .iter()
        .map(|(word, region, _)| {
            (*word, *region, scene.classify(rd, word, region).unwrap().kind)
        })
        .collect();
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(word, region, kind)| (word, region, kind.to_string()))
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(
        std::fs::read(scene.rig.dir().join("flags.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_regions_load_and_old_check_uses_union() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-region-union"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"/regions=usca\nregionalword/1\ncommonword\n";
    let personal = scene.file("region.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "regionalword"), Ok(true));
    assert_eq!(scene.check(rd, "commonword"), Ok(true));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("region.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_rare_bad_duplicate_is_bad_in_either_order() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-rare-bad"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let rare_first = scene.file("rare-first.add", b"dupflorb/?\ndupflorb/!\n");
    let bad_first = scene.file("bad-first.add", b"dupflorb/!\ndupflorb/?\n");
    let first = scene.load_personal("first", aff, dic, rare_first).unwrap();
    let second = scene.load_personal("second", aff, dic, bad_first).unwrap();
    let outcomes =
        [scene.check(first, "dupflorb"), scene.check(second, "dupflorb")];
    assert_eq!(outcomes, [Ok(false), Ok(false)]);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn region_queries_preserve_union_priority_and_legacy_checks() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-query-region"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let personal = scene.file(
        "region.add",
        b"/regions=usca\nregionalword/1\nrareword/?\n\
          dupflorb/?\ndupflorb/!\nreverseflorb/!\nreverseflorb/?\n\
          receive/1\ncommonword\n123/!\n",
    );
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    for (word, region, kind, known) in [
        ("regionalword", "", "good", true),
        ("regionalword", "us", "good", true),
        ("regionalword", "ca", "local", true),
        ("regionalword", "gb", "good", false),
        ("rareword", "ca", "rare", true),
        ("dupflorb", "", "bad", true),
        ("reverseflorb", "us", "bad", true),
        ("receive", "ca", "good", true),
    ] {
        let result = scene.classify(rd, word, region).unwrap();
        assert_eq!((result.kind.as_str(), result.region_known), (kind, known));
    }
    assert_eq!(scene.classify(rd, "regionalword", "US"), Err(Error::Invalid));
    for (word, expected) in [
        ("", true),
        ("123", true),
        ("12.3", true),
        ("123!", false),
        ("commonword", true),
        ("Commonword", true),
        ("COMMONWORD", true),
        ("commonword.", true),
        ("commonword..", true),
        ("unknownquux.", false),
    ] {
        assert_eq!(scene.check(rd, word), Ok(expected), "{word:?}");
    }
    let us = scene.regional_suggest(rd, "regionalwrod", "us").unwrap();
    assert!(us.region_known);
    assert!(us.items.iter().any(|word| word == "regionalword"));
    let ca = scene.regional_suggest(rd, "regionalwrod", "ca").unwrap();
    assert!(ca.region_known);
    assert!(!ca.items.iter().any(|word| word == "regionalword"));
    assert!(
        !scene
            .regional_suggest(rd, "dupflor", "us")
            .unwrap()
            .items
            .iter()
            .any(|word| word == "dupflorb")
    );
    let base = scene.load("base", aff, dic).unwrap();
    let fallback = scene.classify(base, "playing", "us").unwrap();
    assert_eq!(
        (fallback.kind.as_str(), fallback.region_known),
        ("good", false)
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn malformed_regions_do_not_publish_and_name_recovers() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-query-invalid"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (name, bytes) in [
        ("bad-header", &b"/regions=usa\nword\n"[..]),
        ("bad-flag", &b"/regions=usca\nword/3\n"[..]),
    ] {
        let personal = scene.file(name, bytes);
        assert_eq!(
            scene.load_personal("en", aff, dic, personal),
            Err(Error::Invalid)
        );
        assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    }
    let good = scene.file("good.add", b"/regions=usca\nword/1\n");
    assert!(scene.load_personal("en", aff, dic, good).is_ok());
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn header_only_personal_source_preserves_base_and_declares_regions() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-header-only"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"/regions=usca\n";
    let personal = scene.file("header.add", source);
    let rd = scene.load_personal("header", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "receive"), Ok(true));
    assert_eq!(scene.check(rd, "playing"), Ok(true));
    let result = scene.classify(rd, "receive", "ca").unwrap();
    assert_eq!((result.kind.as_str(), result.region_known), ("good", true));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("header.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn region_flags_and_ordered_alternatives_cover_real_base_fallback() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-region-priority"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let base = scene.load("base", aff, dic).unwrap();
    assert_eq!(scene.check(base, "receive"), Ok(true));
    assert_eq!(scene.check(base, "playing"), Ok(true));
    let personal = scene.file(
        "priority.add",
        b"/regions=usca\nregionalrare/?1\nreceive/!1\n\
          playing/1\nplaying/!\nplayingrare/?\nplayingrare/1\n\
          outsidegood/!\noutsidegood/1\nreversegood/1\nreversegood/!\n\
          outsideRare/?\noutsideRare/1\nreverseRare/1\nreverseRare/?\n",
    );
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    for (word, region, kind) in [
        ("regionalrare", "", "good"),
        ("regionalrare", "us", "good"),
        ("regionalrare", "ca", "local"),
        ("receive", "", "bad"),
        ("receive", "us", "bad"),
        ("receive", "ca", "bad"),
        ("playing", "ca", "good"),
        ("playingrare", "ca", "rare"),
        ("outsidegood", "us", "good"),
        ("outsidegood", "ca", "bad"),
        ("reversegood", "us", "good"),
        ("reversegood", "ca", "bad"),
        ("outsideRare", "us", "good"),
        ("outsideRare", "ca", "rare"),
        ("reverseRare", "us", "good"),
        ("reverseRare", "ca", "rare"),
    ] {
        let result = scene.classify(rd, word, region).unwrap();
        assert_eq!((result.kind.as_str(), result.region_known), (kind, true));
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn region_table_rejects_duplicates_and_overflow_but_accepts_ninth() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-region-limits"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (name, bytes) in [
        ("duplicate.add", &b"/regions=usus\nword/1\n"[..]),
        ("duplicate-case.add", &b"/regions=USus\nword/1\n"[..]),
        ("too-many.add", &b"/regions=aabbccddeeffgghhiijj\nword/1\n"[..]),
    ] {
        let personal = scene.file(name, bytes);
        assert_eq!(
            scene.load_personal("en", aff, dic, personal),
            Err(Error::Invalid)
        );
        assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    }
    let source = b"/regions=aabbccddeeffgghhii\nninthword/9\n";
    let personal = scene.file("ninth.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    let ninth = scene.classify(rd, "ninthword", "ii").unwrap();
    assert_eq!((ninth.kind.as_str(), ninth.region_known), ("good", true));
    let other = scene.classify(rd, "ninthword", "aa").unwrap();
    assert_eq!((other.kind.as_str(), other.region_known), ("local", true));
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn late_mixed_case_region_header_applies_to_earlier_entries() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-late-regions"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source =
        b"/encoding=utf-8\nregionalword/1\n/regions=UScA\ncommonword\n";
    let personal = scene.file("late.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    for (region, kind) in [("us", "good"), ("ca", "local")] {
        let result = scene.classify(rd, "regionalword", region).unwrap();
        assert_eq!((result.kind.as_str(), result.region_known), (kind, true));
    }
    assert_eq!(scene.check(rd, "commonword"), Ok(true));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("late.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn unknown_personal_directive_keeps_following_word() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-directive"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"/mystery=thing\npersonalword\n";
    let personal = scene.file("personal.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "personalword"), Ok(true));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("personal.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn ignored_directive_warnings_are_paged_and_owned_by_language() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-warning-pages"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let mut source =
        String::from("# comment\r\n\r\n/unknown=first\r\nwordquux\r\n");
    for i in 0..39 {
        write!(source, "/unknown={i}\r\n").unwrap();
    }
    let personal = scene.file("warnings.add", source.as_bytes());
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "wordquux"), Ok(true));
    let first = scene.warnings(rd, 0).unwrap();
    let second = scene.warnings(rd, first.next).unwrap();
    let all: Vec<_> = first
        .items
        .iter()
        .chain(&second.items)
        .map(|warning| (warning.line, warning.code.as_str()))
        .collect();
    let expected: Vec<_> = core::iter::once(3)
        .chain(5..44)
        .map(|line| (line, "ignored-directive"))
        .collect();
    assert_eq!(all, expected);
    assert_eq!(first.next, 32);
    assert_eq!(second.next, 0);
    let end = scene.warnings(rd, 40).unwrap();
    assert_eq!(end.items, Vec::<spell_format::Warning>::new());
    assert_eq!(end.next, 0);
    assert!(matches!(scene.warnings(rd, 41), Err(Error::Invalid)));
    assert!(matches!(scene.warnings(rd, u64::MAX), Err(Error::Invalid)));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("warnings.add")).unwrap(),
        source.as_bytes()
    );
    let clean = scene.file("clean.add", b"wordquux\n");
    let clean_rd = scene.load_personal("clean", aff, dic, clean).unwrap();
    let clean_warnings = scene.warnings(clean_rd, 0).unwrap();
    assert_eq!(clean_warnings.items, Vec::<spell_format::Warning>::new());
    assert_eq!(clean_warnings.next, 0);
    let base = scene.load("base", aff, dic).unwrap();
    let base_warnings = scene.warnings(base, 0).unwrap();
    assert_eq!(base_warnings.items, Vec::<spell_format::Warning>::new());
    assert_eq!(base_warnings.next, 0);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn recognized_invalid_headers_do_not_publish_warning_report() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-warning-invalid"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (name, source, error) in [
        (
            "encoding.add",
            &b"/unknown=one\n/encoding=latin1\nword\n"[..],
            Error::Unsupported,
        ),
        (
            "region.add",
            &b"/unknown=one\n/regions=usc\nword\n"[..],
            Error::Invalid,
        ),
        (
            "late-encoding.add",
            &b"/unknown=one\nwordquux\n/encoding=utf-8\n"[..],
            Error::Unsupported,
        ),
    ] {
        let personal = scene.file(name, source);
        assert_eq!(scene.load_personal("en", aff, dic, personal), Err(error));
        assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/en").is_err());
    }
    let good = scene.file("good.add", b"/unknown=one\nwordquux\n");
    let rd = scene.load_personal("en", aff, dic, good).unwrap();
    assert_eq!(scene.check(rd, "wordquux"), Ok(true));
    let report = scene.warnings(rd, 0).unwrap();
    assert_eq!(
        report
            .items
            .iter()
            .map(|w| (w.line, w.code.as_str()))
            .collect::<Vec<_>>(),
        vec![(1, "ignored-directive")]
    );
    assert_eq!(report.next, 0);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn unknown_header_prefixes_warn_without_masking_recognized_headers() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-warning-header"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"/encoding=utf-8\n/encoding-extra=utf-8\nregionalword/1\n\
        /regions-extra=usca\n/regions=usca\n";
    let personal = scene.file("headers.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    let report = scene.warnings(rd, 0).unwrap();
    let entries: Vec<_> = report
        .items
        .iter()
        .map(|warning| (warning.line, warning.code.as_str()))
        .collect();
    assert_eq!(
        entries,
        vec![(2, "ignored-directive"), (4, "ignored-directive")]
    );
    assert_eq!(report.next, 0);
    for (region, kind) in [("us", "good"), ("ca", "local")] {
        let result = scene.classify(rd, "regionalword", region).unwrap();
        assert_eq!((result.kind.as_str(), result.region_known), (kind, true));
    }
    assert_eq!(
        std::fs::read(scene.rig.dir().join("headers.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn warnings_remain_owned_snapshots_after_another_load_and_source_change() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-warning-owner"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let first_source = scene.file("first.add", b"/first\nwordquux\n/second\n");
    let first = scene.load_personal("first", aff, dic, first_source).unwrap();
    let second_source =
        scene.file("second.add", b"# comment\n\n/other\nwordflorb\n");
    let second =
        scene.load_personal("second", aff, dic, second_source).unwrap();
    std::fs::write(scene.rig.dir().join("first.add"), b"changed\n").unwrap();
    let first_report = scene.warnings(first, 0).unwrap();
    let first_entries: Vec<_> = first_report
        .items
        .iter()
        .map(|warning| (warning.line, warning.code.as_str()))
        .collect();
    assert_eq!(
        first_entries,
        vec![(1, "ignored-directive"), (3, "ignored-directive")]
    );
    assert_eq!(first_report.next, 0);
    let second_report = scene.warnings(second, 0).unwrap();
    let second_entries: Vec<_> = second_report
        .items
        .iter()
        .map(|warning| (warning.line, warning.code.as_str()))
        .collect();
    assert_eq!(second_entries, vec![(3, "ignored-directive")]);
    assert_eq!(second_report.next, 0);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn exact_apostrophe_form_does_not_accept_inferred_uppercase() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-exact-apostrophe"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"l'Word/=\n";
    let personal = scene.file("exact.add", source);
    let rd = scene.load_personal("exact", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "l'Word"), Ok(true));
    assert_eq!(scene.check(rd, "L'WORD"), Ok(false));
    assert_eq!(scene.check(rd, "l'word"), Ok(false));
    assert_eq!(scene.check(rd, "L'Word"), Ok(false));
    assert_eq!(scene.classify(rd, "L'WORD", "").unwrap().kind, "bad");
    assert_eq!(
        std::fs::read(scene.rig.dir().join("exact.add")).unwrap(),
        source
    );
    let plain_source = b"l'Word\n";
    let plain = scene.file("plain.add", plain_source);
    let plain_rd = scene.load_personal("plain", aff, dic, plain).unwrap();
    assert_eq!(scene.check(plain_rd, "L'WORD"), Ok(true));
    assert_eq!(scene.check(plain_rd, "L'Word"), Ok(false));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("plain.add")).unwrap(),
        plain_source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn explicit_dotted_bad_beats_good_bare_form() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-dot-bad"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"dotquux\ndotquux./!\n";
    let personal = scene.file("dot.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "dotquux"), Ok(true));
    assert_eq!(scene.check(rd, "dotquux."), Ok(false));
    assert_eq!(scene.classify(rd, "dotquux.", "").unwrap().kind, "bad");
    assert_eq!(std::fs::read(scene.rig.dir().join("dot.add")).unwrap(), source);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn explicit_dotted_rare_beats_good_bare_form() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-dot-rare"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"dotquux\ndotquux./?\n";
    let personal = scene.file("dot.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "dotquux"), Ok(true));
    assert_eq!(scene.check(rd, "dotquux."), Ok(true));
    assert_eq!(scene.classify(rd, "dotquux.", "").unwrap().kind, "rare");
    assert_eq!(std::fs::read(scene.rig.dir().join("dot.add")).unwrap(), source);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn nearest_dotted_good_beats_shorter_bad_form() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-dot-nearest"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"dotquux/!\ndotquux.\n";
    let personal = scene.file("dot.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "dotquux"), Ok(false));
    assert_eq!(scene.check(rd, "dotquux."), Ok(true));
    assert_eq!(scene.classify(rd, "dotquux..", "").unwrap().kind, "good");
    assert_eq!(std::fs::read(scene.rig.dir().join("dot.add")).unwrap(), source);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn declared_forms_choose_nearest_period_in_both_source_orders() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-form-order"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (lang, source) in [
        ("forward", &b"dotquux\ndotquux./!\ndotquux../?\n"[..]),
        ("reverse", &b"dotquux../?\ndotquux./!\ndotquux\n"[..]),
    ] {
        let personal = scene.file(lang, source);
        let rd = scene.load_personal(lang, aff, dic, personal).unwrap();
        for (word, kind, accepted) in [
            ("dotquux", "good", true),
            ("dotquux.", "bad", false),
            ("dotquux..", "rare", true),
            ("dotquux...", "rare", true),
        ] {
            assert_eq!(scene.check(rd, word), Ok(accepted), "{lang} {word}");
            assert_eq!(scene.classify(rd, word, "").unwrap().kind, kind);
        }
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
    }
    for (lang, source) in [
        ("doublefirst", &b"dotquux../!\ndotquux\n"[..]),
        ("doublelast", &b"dotquux\ndotquux../!\n"[..]),
    ] {
        let personal = scene.file(lang, source);
        let rd = scene.load_personal(lang, aff, dic, personal).unwrap();
        assert_eq!(scene.check(rd, "dotquux."), Ok(true));
        assert_eq!(scene.check(rd, "dotquux.."), Ok(false));
        assert_eq!(scene.classify(rd, "dotquux..", "").unwrap().kind, "bad");
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn intrinsic_base_regions_and_warning_snapshots_remain_distinct() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-form-region"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let base = scene.load("base", aff, dic).unwrap();
    assert_eq!(scene.check(base, "playing"), Ok(true));
    assert_eq!(scene.check(base, "unknownquux."), Ok(false));
    let source = b"/regions=usca\n/mystery=one\n123/!\n\
        scopequux/1\nscopequux./!\nscopequux../?\n";
    let personal = scene.file("region.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    for (word, accepted) in [
        ("", true),
        ("123", true),
        ("12.3", true),
        ("123!", false),
        ("123.", true),
        ("123..", true),
    ] {
        assert_eq!(scene.check(rd, word), Ok(accepted), "{word:?}");
    }
    for (word, region, kind, known) in [
        ("scopequux", "us", "good", true),
        ("scopequux", "ca", "local", true),
        ("scopequux.", "us", "bad", true),
        ("scopequux..", "ca", "rare", true),
        ("scopequux...", "gb", "rare", false),
    ] {
        let result = scene.classify(rd, word, region).unwrap();
        assert_eq!((result.kind.as_str(), result.region_known), (kind, known));
    }
    let warnings = scene.warnings(rd, 0).unwrap();
    let items: Vec<_> = warnings
        .items
        .iter()
        .map(|warning| (warning.line, warning.code.as_str()))
        .collect();
    assert_eq!(items, vec![(2, "ignored-directive")]);
    assert_eq!(warnings.next, 0);
    assert_eq!(
        std::fs::read(scene.rig.dir().join("region.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn suggestions_never_return_forms_rejected_by_shared_classifier() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-form-suggest"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"/regions=usca\nExactWord/=\nbadword/!\nlocalword/1\n";
    let personal = scene.file("forms.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    for query in ["exactwrod", "badwrod", "localwrod"] {
        let suggestions = scene.regional_suggest(rd, query, "ca").unwrap();
        for word in suggestions.items {
            let result = scene.classify(rd, &word, "ca").unwrap();
            assert!(
                matches!(result.kind.as_str(), "good" | "rare"),
                "{word}: {}",
                result.kind
            );
        }
    }
    assert_eq!(
        std::fs::read(scene.rig.dir().join("forms.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn literal_trailing_backslash_recovers_stored_exact_form() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-literal-trail"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"anchorquux\ntrail\\/=\n";
    let personal = scene.file("literal.add", source);
    let loaded = scene.load_personal("en", aff, dic, personal);
    assert_eq!(
        std::fs::read(scene.rig.dir().join("literal.add")).unwrap(),
        source
    );
    let rd = loaded.unwrap();
    assert_eq!(scene.check(rd, "anchorquux"), Ok(true));
    assert_eq!(scene.check(rd, "neverknownquux"), Ok(false));
    assert_eq!(scene.check(rd, "trail\\"), Ok(true));
    assert_eq!(scene.check(rd, "TRAIL\\"), Ok(false));
    assert_eq!(scene.classify(rd, "TRAIL\\", "").unwrap().kind, "bad");
    let suggested = scene.suggest(rd, "TRALI\\").unwrap();
    assert!(suggested.items.iter().any(|item| item == "trail\\"));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("literal.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn literal_positions_keep_counts_and_plain_case_with_real_sources() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-literal-count"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let cases = [
        ("leadone", r"\leadquux", r"\Leadquux", r"\\leadquux", "leadquux"),
        ("leadtwo", r"\\leadquux", r"\\Leadquux", r"\leadquux", "leadquux"),
        ("innerone", r"inter\quux", r"Inter\quux", r"inter\\quux", "interquux"),
        (
            "innertwo",
            r"inter\\quux",
            r"Inter\\quux",
            r"inter\quux",
            "interquux",
        ),
        ("tailone", r"tailquux\", r"Tailquux\", r"tailquux\\", "tailquux"),
        ("tailtwo", r"tailquux\\", r"Tailquux\\", r"tailquux\", "tailquux"),
    ];
    for (lang, word, title, wrong_count, joined) in cases {
        let file = format!("{lang}.add");
        let source = format!("# literal source\r\n{word}\r\n");
        let personal = scene.file(&file, source.as_bytes());
        let loaded = scene.load_personal(lang, aff, dic, personal);
        assert_eq!(
            std::fs::read(scene.rig.dir().join(&file)).unwrap(),
            source.as_bytes()
        );
        let rd = loaded.unwrap();
        let upper = word.to_uppercase();
        for (query, accepted) in [
            (word, true),
            (title, true),
            (upper.as_str(), true),
            (wrong_count, false),
            (joined, false),
            ("receive", true),
            ("neverknownquux", false),
        ] {
            assert_eq!(
                scene.check(rd, query),
                Ok(accepted),
                "{lang} {query:?}"
            );
        }
        assert_eq!(
            std::fs::read(scene.rig.dir().join(&file)).unwrap(),
            source.as_bytes()
        );
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn backslash_only_keys_keep_counts_without_changing_intrinsic_acceptance() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-literal-only"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let base = scene.load("base", aff, dic).unwrap();
    assert_eq!(scene.check(base, "receive"), Ok(true));
    assert_eq!(scene.check(base, r"\"), Ok(false));
    assert_eq!(scene.check(base, r"\\"), Ok(false));
    for (lang, word, other) in [("one", r"\", r"\\"), ("two", r"\\", r"\")] {
        let source = format!("{word}/=\n123/!\n");
        let personal = scene.file(lang, source.as_bytes());
        let loaded = scene.load_personal(lang, aff, dic, personal);
        assert_eq!(
            std::fs::read(scene.rig.dir().join(lang)).unwrap(),
            source.as_bytes()
        );
        let rd = loaded.unwrap();
        for (query, accepted) in [
            (word, true),
            (other, false),
            ("", true),
            ("123", true),
            ("receive", true),
            ("neverknownquux", false),
        ] {
            assert_eq!(
                scene.check(rd, query),
                Ok(accepted),
                "{lang} {query:?}"
            );
        }
        assert_eq!(scene.classify(rd, "123", "").unwrap().kind, "good");
        assert_eq!(
            std::fs::read(scene.rig.dir().join(lang)).unwrap(),
            source.as_bytes()
        );
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn literal_flag_delimiters_retain_exact_rare_and_bad_metadata() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-literal-flags"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"\\exactlead/=\nrare\\quux/?\nbadquux\\/!\n";
    let personal = scene.file("flags.add", source);
    let loaded = scene.load_personal("custom", aff, dic, personal);
    assert_eq!(
        std::fs::read(scene.rig.dir().join("flags.add")).unwrap(),
        source
    );
    let rd = loaded.unwrap();
    for (word, kind, accepted) in [
        (r"\exactlead", "good", true),
        (r"\Exactlead", "bad", false),
        (r"\EXACTLEAD", "bad", false),
        (r"\\exactlead", "bad", false),
        (r"rare\quux", "rare", true),
        (r"Rare\quux", "rare", true),
        (r"RARE\QUUX", "rare", true),
        (r"badquux\", "bad", false),
        (r"Badquux\", "bad", false),
        (r"BADQUUX\", "bad", false),
        ("receive", "good", true),
        ("neverknownquux", "bad", false),
    ] {
        assert_eq!(scene.check(rd, word), Ok(accepted), "{word:?}");
        assert_eq!(scene.classify(rd, word, "").unwrap().kind, kind);
    }
    assert_eq!(
        std::fs::read(scene.rig.dir().join("flags.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn trailing_literal_scopes_keep_union_unknown_and_exact_case_rules() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-literal-scope"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let source = b"/regions=usca\nscopequux\\/1\nexactscope\\/=?1\n123/!\n";
    let personal = scene.file("scope.add", source);
    let loaded = scene.load_personal("custom", aff, dic, personal);
    assert_eq!(
        std::fs::read(scene.rig.dir().join("scope.add")).unwrap(),
        source
    );
    let rd = loaded.unwrap();
    for (word, region, kind, known) in [
        (r"scopequux\", "", "good", true),
        (r"scopequux\", "us", "good", true),
        (r"scopequux\", "ca", "local", true),
        (r"Scopequux\", "us", "good", true),
        (r"SCOPEQUUX\", "ca", "local", true),
        (r"scopequux\", "gb", "good", false),
        (r"scopequux\.", "ca", "local", true),
        (r"exactscope\", "us", "good", true),
        (r"exactscope\", "ca", "local", true),
        (r"EXACTSCOPE\", "us", "bad", true),
        (r"scopequux\\", "us", "bad", true),
        ("123", "ca", "good", true),
        ("receive", "ca", "good", true),
        ("neverknownquux", "ca", "bad", true),
    ] {
        let result = scene.classify(rd, word, region).unwrap();
        assert_eq!((result.kind.as_str(), result.region_known), (kind, known));
    }
    assert_eq!(scene.check(rd, r"scopequux\"), Ok(true));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("scope.add")).unwrap(),
        source
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn literal_duplicate_priority_is_the_same_in_both_source_orders() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-literal-merge"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (lang, source) in [
        (
            "forward",
            &b"goodquux\\/?\ngoodquux\\/!\ngoodquux\\\n\
                badquux\\/?\nbadquux\\/!\nrarequux\\/?\n"[..],
        ),
        (
            "reverse",
            &b"rarequux\\/?\nbadquux\\/!\nbadquux\\/?\n\
                goodquux\\\ngoodquux\\/!\ngoodquux\\/?\n"[..],
        ),
    ] {
        let personal = scene.file(lang, source);
        let loaded = scene.load_personal(lang, aff, dic, personal);
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
        let rd = loaded.unwrap();
        for (word, kind, accepted) in [
            (r"goodquux\", "good", true),
            (r"GOODQUUX\", "good", true),
            (r"badquux\", "bad", false),
            (r"BADQUUX\", "bad", false),
            (r"rarequux\", "rare", true),
            (r"RAREQUUX\", "rare", true),
            ("receive", "good", true),
            ("neverknownquux", "bad", false),
        ] {
            assert_eq!(scene.check(rd, word), Ok(accepted), "{lang} {word:?}");
            assert_eq!(scene.classify(rd, word, "").unwrap().kind, kind);
        }
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn nearest_literal_period_key_wins_without_reordering_punctuation() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-literal-period"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (lang, source) in [
        ("forward", &b"trail\\/!\ntrail\\.\ntrail\\../?\n"[..]),
        ("reverse", &b"trail\\../?\ntrail\\.\ntrail\\/!\n"[..]),
    ] {
        let personal = scene.file(lang, source);
        let loaded = scene.load_personal(lang, aff, dic, personal);
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
        let rd = loaded.unwrap();
        for (word, kind, accepted) in [
            (r"trail\", "bad", false),
            (r"trail\.", "good", true),
            (r"trail\..", "rare", true),
            (r"trail\...", "rare", true),
            (r"trail.\", "bad", false),
            (r"trail.\.", "bad", false),
            ("receive", "good", true),
            ("neverknownquux", "bad", false),
        ] {
            assert_eq!(scene.check(rd, word), Ok(accepted), "{lang} {word:?}");
            assert_eq!(scene.classify(rd, word, "").unwrap().kind, kind);
        }
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn explicit_literal_dotted_bad_keeps_its_nearest_priority() {
    let scene =
        core::mem::ManuallyDrop::new(Scene::new("spell-literal-dotbad"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    for (lang, source) in [
        ("forward", &b"trail\\\ntrail\\./!\n"[..]),
        ("reverse", &b"trail\\./!\ntrail\\\n"[..]),
    ] {
        let personal = scene.file(lang, source);
        let loaded = scene.load_personal(lang, aff, dic, personal);
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
        let rd = loaded.unwrap();
        for (word, kind, accepted) in [
            (r"trail\", "good", true),
            (r"trail\.", "bad", false),
            (r"trail\..", "bad", false),
            (r"trail.\", "bad", false),
            ("receive", "good", true),
            ("neverknownquux", "bad", false),
        ] {
            assert_eq!(scene.check(rd, word), Ok(accepted), "{lang} {word:?}");
            assert_eq!(scene.classify(rd, word, "").unwrap().kind, kind);
        }
        assert_eq!(std::fs::read(scene.rig.dir().join(lang)).unwrap(), source);
    }
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn literal_limits_count_utf8_word_bytes_and_allow_failed_name_retry() {
    let scene = core::mem::ManuallyDrop::new(Scene::new("spell-literal-limit"));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let prefix = "é".repeat(179);
    let internal = format!("{prefix}\\z");
    let trailing = format!("{prefix}q\\");
    assert_eq!(internal.len(), 360);
    assert_eq!(trailing.len(), 360);
    let source = format!("{internal}/=\n{trailing}/=\n");
    let personal = scene.file("limit.add", source.as_bytes());
    let loaded = scene.load_personal("edge", aff, dic, personal);
    assert_eq!(
        std::fs::read(scene.rig.dir().join("limit.add")).unwrap(),
        source.as_bytes()
    );
    let rd = loaded.unwrap();
    assert_eq!(scene.check(rd, &internal), Ok(true));
    assert_eq!(scene.check(rd, &trailing), Ok(true));
    assert_eq!(scene.check(rd, &internal.to_uppercase()), Ok(false));
    assert_eq!(scene.check(rd, "receive"), Ok(true));
    assert_eq!(scene.check(rd, "neverknownquux"), Ok(false));
    let overlong = format!("{prefix}qq\\");
    assert_eq!(overlong.len(), 361);
    let invalid = format!("{overlong}/=\n");
    let too_long = scene.file("overlong.add", invalid.as_bytes());
    let failed = scene.load_personal("retry", aff, dic, too_long);
    assert_eq!(
        std::fs::read(scene.rig.dir().join("overlong.add")).unwrap(),
        invalid.as_bytes()
    );
    assert_eq!(failed, Err(Error::NoSpace));
    assert!(cell::resolve(&scene.calls(), ROOT, "/self/spell/retry").is_err());
    let retried = scene.load_personal("retry", aff, dic, personal).unwrap();
    assert_eq!(scene.check(retried, &trailing), Ok(true));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("limit.add")).unwrap(),
        source.as_bytes()
    );
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

fn personal_pass_case(name: &str, source: &[u8]) {
    let scene = core::mem::ManuallyDrop::new(Scene::new(name));
    eprintln!("spell fixture: {}", scene.rig.dir().display());
    let aff = scene.file("en.aff", AFF);
    let dic = scene.file("en.dic", DIC);
    let personal = scene.file("pass.add", source);
    let rd = scene.load_personal("en", aff, dic, personal).unwrap();
    assert_eq!(scene.check(rd, "anchorquux"), Ok(true));
    assert_eq!(scene.check(rd, "neverknownquux"), Ok(false));
    assert_eq!(
        std::fs::read(scene.rig.dir().join("pass.add")).unwrap(),
        source
    );
    let expected = [
        ("florb", false, "bad"),
        ("Florb", false, "bad"),
        ("FLORB", false, "bad"),
        ("lanequux", false, "bad"),
        ("Lanequux", true, "good"),
        ("LANEQUUX", true, "good"),
        ("rarequux", true, "rare"),
        ("Rarequux", true, "good"),
        ("RAREQUUX", true, "good"),
    ];
    let actual: Vec<_> = expected
        .iter()
        .map(|(word, _, _)| {
            let check = scene.check(rd, word);
            let kind = scene.classify(rd, word, "").map(|result| result.kind);
            (*word, check, kind)
        })
        .collect();
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(word, check, kind)| (word, Ok(check), Ok(kind.to_string())))
        .collect();
    assert_eq!(actual, expected);
    drop(core::mem::ManuallyDrop::into_inner(scene));
}

#[test]
fn personal_word_pass_precedence_forward() {
    personal_pass_case(
        "spell-pass-forward",
        b"anchorquux\nflorb/!\nflorb/=\nlanequux\nlanequux/=!\n\
          rarequux\nrarequux/=?\n",
    );
}

#[test]
fn personal_word_pass_precedence_reverse() {
    personal_pass_case(
        "spell-pass-reverse",
        b"anchorquux\nrarequux/=?\nrarequux\nlanequux/=!\nlanequux\n\
          florb/=\nflorb/!\n",
    );
}
