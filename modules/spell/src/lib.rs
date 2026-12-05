#![no_std]
#![forbid(unsafe_code)]
//! Parsed Hunspell dictionaries served from authorized Source Resources.
//!
//! ```
//! let module = reovim_module_spell::boot("");
//! assert!(!module.drivers.is_empty());
//! ```

extern crate alloc;

mod input;
mod personal;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Hash, Module, Rd,
    Reply, Rights,
};
use reovim_spell_api::{
    spell, spell_format, spell_open, spell_personal, spell_query,
};
use spellbook::Dictionary;

const AFF_LIMIT: usize = 1 << 20;
const DIC_LIMIT: usize = 8 << 20;
const PERSONAL_LIMIT: usize = 1 << 20;
const SUGGESTIONS: usize = 16;
const OPEN: Flags = Flags::READ.union(Flags::WRITE);

#[derive(Default)]
struct State {
    home: Option<Rd>,
    opener: Option<Rd>,
    loading: BTreeSet<String>,
    languages: BTreeMap<Rd, Language>,
    names: BTreeSet<String>,
    handles: BTreeMap<u64, Rd>,
    next: u64,
}

struct Spell {
    decls: [Decl; 5],
    state: RefCell<State>,
}

struct Language {
    base: Dictionary,
    personal: Option<personal::Personal>,
}

impl Language {
    fn classify(&self, word: &str, region: &str) -> (personal::Kind, bool) {
        let Some(personal) = &self.personal else {
            return (base_kind(&self.base, word), region.is_empty());
        };
        personal.classify(word, region, &self.base)
    }

    fn suggest(&self, word: &str, region: &str) -> Vec<String> {
        let Some(personal) = &self.personal else {
            let mut found = Vec::new();
            self.base.suggest(word, &mut found);
            return found;
        };
        personal.suggest(word, region, &self.base)
    }
}

fn base_kind(base: &Dictionary, word: &str) -> personal::Kind {
    if base.check(word) { personal::Kind::Good } else { personal::Kind::Bad }
}

/// Link the portable Spell Module under `/module/spell`.
///
/// ```
/// let module = reovim_module_spell::boot("");
/// assert_eq!(module.drivers.len(), 1);
/// ```
#[must_use]
pub fn boot(_: &str) -> Booted {
    let spell = Rc::new(Spell {
        decls: [
            spell_open::decl(),
            spell_personal::decl(),
            spell::decl(),
            spell_query::decl(),
            spell_format::decl(),
        ],
        state: RefCell::default(),
    });
    Booted { module: spell.clone(), drivers: alloc::vec![spell] }
}

fn valid_language(lang: &str) -> bool {
    let mut bytes = lang.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && lang.len() <= 16
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn utf8(bytes: &[u8]) -> Result<&str, Error> {
    core::str::from_utf8(bytes).map_err(|_| Error::Invalid)
}

fn encoding(aff: &str) -> Result<(), Error> {
    let set = aff.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("SET")).then(|| (words.next(), words.next()))
    });
    match set {
        Some((Some("UTF-8"), None)) => Ok(()),
        Some((Some(_), None)) => Err(Error::Unsupported),
        _ => Err(Error::Invalid),
    }
}

const fn valid_word(word: &str) -> Result<(), Error> {
    if word.len() > spellbook::MAX_WORD_LEN {
        Err(Error::NoSpace)
    } else {
        Ok(())
    }
}

fn valid_region(region: &str) -> Result<(), Error> {
    if region.is_empty()
        || region.len() == 2
            && region.bytes().all(|byte| byte.is_ascii_lowercase())
    {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

fn bounded_suggestions(found: Vec<String>) -> spell::Suggestions {
    let truncated = found.len() > SUGGESTIONS
        || found.iter().any(|s| s.len() > spellbook::MAX_WORD_LEN);
    let items = found
        .into_iter()
        .filter(|s| s.len() <= spellbook::MAX_WORD_LEN)
        .take(SUGGESTIONS)
        .collect();
    spell::Suggestions { items, truncated }
}

impl Spell {
    fn reserve(&self, lang: &str) -> Result<Rd, Error> {
        let mut state = self.state.borrow_mut();
        let home = state.home.ok_or(Error::Gone)?;
        if state.loading.contains(lang) || state.names.contains(lang) {
            return Err(Error::Busy);
        }
        state.loading.insert(lang.to_string());
        Ok(home)
    }

    fn parsed(ctx: &dyn Calls, aff: Rd, dic: Rd) -> Result<Dictionary, Error> {
        let aff = input::Input::open(ctx, aff, AFF_LIMIT)?;
        let result = Self::parse_with_aff(ctx, &aff, dic);
        aff.close(ctx)?;
        result
    }

    fn parse_with_aff(
        ctx: &dyn Calls,
        aff: &input::Input,
        dic: Rd,
    ) -> Result<Dictionary, Error> {
        let dic = input::Input::open(ctx, dic, DIC_LIMIT)?;
        let result = Self::parse_pair(ctx, aff, &dic);
        dic.close(ctx)?;
        result
    }

    fn parse_pair(
        ctx: &dyn Calls,
        aff: &input::Input,
        dic: &input::Input,
    ) -> Result<Dictionary, Error> {
        let aff_bytes = aff.bytes(ctx)?;
        let dic_bytes = dic.bytes(ctx)?;
        let parsed = (|| {
            let aff_text = utf8(&aff_bytes)?;
            let dic_text = utf8(&dic_bytes)?;
            encoding(aff_text)?;
            Dictionary::new(aff_text, dic_text).map_err(|_| Error::Invalid)
        })();
        aff.validate(ctx)?;
        dic.validate(ctx)?;
        parsed
    }

    fn publish(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        lang: &str,
        dict: Language,
    ) -> Result<Rd, Error> {
        let rd = ctx.register(DriverId(0), home, None)?;
        self.state.borrow_mut().languages.insert(rd, dict);
        if let Err(error) = ctx.report(rd, Flags::READ, &self.decls[2..]) {
            self.state.borrow_mut().languages.remove(&rd);
            let _ = ctx.unregister(rd);
            return Err(error);
        }
        if let Err(error) = ctx.name(rd, Some(lang)) {
            self.state.borrow_mut().languages.remove(&rd);
            let _ = ctx.unregister(rd);
            return Err(error);
        }
        self.state.borrow_mut().names.insert(lang.to_string());
        Ok(rd)
    }

    fn load_language(
        &self,
        ctx: &dyn Calls,
        args: &spell_open::Load,
    ) -> Result<Rd, Error> {
        if !valid_language(&args.lang) {
            return Err(Error::Invalid);
        }
        let home = self.reserve(&args.lang)?;
        let result = Self::parsed(ctx, args.aff, args.dic)
            .map(|base| Language { base, personal: None })
            .and_then(|dict| self.publish(ctx, home, &args.lang, dict));
        self.state.borrow_mut().loading.remove(&args.lang);
        result
    }

    fn load_personal(
        &self,
        ctx: &dyn Calls,
        args: &spell_personal::Load,
    ) -> Result<Rd, Error> {
        if !valid_language(&args.lang) {
            return Err(Error::Invalid);
        }
        let home = self.reserve(&args.lang)?;
        let result =
            Self::parsed_personal(ctx, args.aff, args.dic, args.personal)
                .and_then(|dict| self.publish(ctx, home, &args.lang, dict));
        self.state.borrow_mut().loading.remove(&args.lang);
        result
    }

    fn parsed_personal(
        ctx: &dyn Calls,
        aff: Rd,
        dic: Rd,
        personal: Rd,
    ) -> Result<Language, Error> {
        let aff = input::Input::open(ctx, aff, AFF_LIMIT)?;
        let result = Self::parse_personal_with_aff(ctx, &aff, dic, personal);
        aff.close(ctx)?;
        result
    }

    fn parse_personal_with_aff(
        ctx: &dyn Calls,
        aff: &input::Input,
        dic: Rd,
        personal: Rd,
    ) -> Result<Language, Error> {
        let dic = input::Input::open(ctx, dic, DIC_LIMIT)?;
        let result = Self::parse_personal_pair(ctx, aff, &dic, personal);
        dic.close(ctx)?;
        result
    }

    fn parse_personal_pair(
        ctx: &dyn Calls,
        aff: &input::Input,
        dic: &input::Input,
        personal: Rd,
    ) -> Result<Language, Error> {
        let personal = input::Input::open(ctx, personal, PERSONAL_LIMIT)?;
        let result = (|| {
            let base = Self::parse_pair(ctx, aff, dic)?;
            let bytes = personal.bytes(ctx)?;
            let personal = personal::Personal::parse(&bytes)?;
            Ok(Language { base, personal: Some(personal) })
        })();
        let final_read = personal.validate(ctx);
        personal.close(ctx)?;
        final_read?;
        let language = result?;
        aff.validate(ctx)?;
        dic.validate(ctx)?;
        Ok(language)
    }

    fn handle(&self, h: u64) -> Result<Rd, Error> {
        self.state.borrow().handles.get(&h).copied().ok_or(Error::Closed)
    }

    fn suggested(
        &self,
        rd: Rd,
        word: &str,
        region: &str,
    ) -> Result<(spell::Suggestions, bool), Error> {
        valid_word(word)?;
        valid_region(region)?;
        let state = self.state.borrow();
        let dict = state.languages.get(&rd).ok_or(Error::Gone)?;
        let found = dict.suggest(word, region);
        let known = dict.classify(word, region).1;
        Ok((bounded_suggestions(found), known))
    }

    fn called(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let state = self.state.borrow();
        let opener = state.opener == Some(rd);
        drop(state);
        if opener && api == spell_open::hash() {
            spell_open::dispatch(self, ctx, rd, method, input)
        } else if opener && api == spell_personal::hash() {
            spell_personal::dispatch(self, ctx, rd, method, input)
        } else if !opener && api == spell::hash() {
            spell::dispatch(self, ctx, rd, method, input)
        } else if !opener && api == spell_query::hash() {
            spell_query::dispatch(self, ctx, rd, method, input)
        } else if !opener && api == spell_format::hash() {
            spell_format::dispatch(self, ctx, rd, method, input)
        } else {
            Err(Error::Unsupported)
        }
    }
}

impl spell_open::Api for Spell {
    fn load(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: spell_open::Load,
    ) -> Result<Rd, Error> {
        self.load_language(ctx, &args)
    }
}

impl spell_personal::Api for Spell {
    fn load(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: spell_personal::Load,
    ) -> Result<Rd, Error> {
        self.load_personal(ctx, &args)
    }
}

impl spell::Api for Spell {
    fn check(
        &self,
        _: &dyn Calls,
        rd: Rd,
        word: String,
    ) -> Result<bool, Error> {
        valid_word(&word)?;
        let state = self.state.borrow();
        let dict = state.languages.get(&rd).ok_or(Error::Gone)?;
        Ok(dict.classify(&word, "").0.accepted())
    }

    fn suggest(
        &self,
        _: &dyn Calls,
        rd: Rd,
        word: String,
    ) -> Result<spell::Suggestions, Error> {
        self.suggested(rd, &word, "").map(|(answer, _)| answer)
    }
}

impl spell_query::Api for Spell {
    fn classify(
        &self,
        _: &dyn Calls,
        rd: Rd,
        query: spell_query::Query,
    ) -> Result<spell_query::Classified, Error> {
        valid_word(&query.word)?;
        valid_region(&query.region)?;
        let state = self.state.borrow();
        let dict = state.languages.get(&rd).ok_or(Error::Gone)?;
        let (kind, region_known) = dict.classify(&query.word, &query.region);
        Ok(spell_query::Classified {
            kind: kind.name().to_string(),
            region_known,
        })
    }

    fn suggest(
        &self,
        _: &dyn Calls,
        rd: Rd,
        query: spell_query::Query,
    ) -> Result<spell_query::QuerySuggestions, Error> {
        let (answer, region_known) =
            self.suggested(rd, &query.word, &query.region)?;
        Ok(spell_query::QuerySuggestions {
            items: answer.items,
            truncated: answer.truncated,
            region_known,
        })
    }
}

impl spell_format::Api for Spell {
    fn warnings(
        &self,
        _: &dyn Calls,
        rd: Rd,
        first: u64,
    ) -> Result<spell_format::Warnings, Error> {
        let state = self.state.borrow();
        let dict = state.languages.get(&rd).ok_or(Error::Gone)?;
        let lines = dict
            .personal
            .as_ref()
            .map_or(&[][..], personal::Personal::warnings);
        let first = usize::try_from(first).map_err(|_| Error::Invalid)?;
        if first > lines.len() {
            return Err(Error::Invalid);
        }
        let end = first.saturating_add(32).min(lines.len());
        let next = if end == lines.len() { 0 } else { end as u64 };
        let items = lines[first..end]
            .iter()
            .map(|line| spell_format::Warning {
                line: *line,
                code: "ignored-directive".to_string(),
            })
            .collect();
        Ok(spell_format::Warnings { items, next })
    }
}

impl Module for Spell {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let open = ctx.register(DriverId(0), home, Some("open"))?;
        if let Err(error) = ctx.report(open, OPEN, &self.decls[..2]) {
            let _ = ctx.unregister(open);
            return Err(error);
        }
        let mut state = self.state.borrow_mut();
        state.home = Some(home);
        state.opener = Some(open);
        Ok(())
    }
}

impl Driver for Spell {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        let mut state = self.state.borrow_mut();
        if state.opener != Some(rd) && !state.languages.contains_key(&rd) {
            return Reply::err(Error::Gone);
        }
        let Some(next) = state.next.checked_add(1) else {
            return Reply::err(Error::NoSpace);
        };
        state.next = next;
        state.handles.insert(next, rd);
        Reply::ok(next)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let result = self
            .handle(h)
            .and_then(|rd| self.called(ctx, rd, api, method, input));
        result.into()
    }

    fn close(&self, _: &dyn Calls, h: u64) -> Reply<()> {
        if self.state.borrow_mut().handles.remove(&h).is_some() {
            Reply::ok(())
        } else {
            Reply::err(Error::Closed)
        }
    }
}
