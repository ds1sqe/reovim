//! A bounded, read-only profile of Neovim personal word lists.

mod case;

#[cfg(test)]
mod tests;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::Error;
use spellbook::Dictionary;

const PERSONAL_AFF: &str = "SET UTF-8\nKEEPCASE K\nBREAK 0\n";
const EMPTY_DIC: &str = "0\n";
const ALL_REGIONS: u16 = (1 << 9) - 1;
// Native end-record order is semantic; see Neovim spell_defs.h.
const REGION: u8 = 0x01;
const RARE: u8 = 0x08;
const BANNED: u8 = 0x10;
const FIXED: u8 = 0xc0;
const KEEP: u8 = 0x80;

pub struct Personal {
    good: Dictionary,
    rare: Dictionary,
    intrinsic: Dictionary,
    forms: BTreeMap<String, Vec<Form>>,
    regions: Vec<[u8; 2]>,
    warnings: Vec<u64>,
}

#[derive(Default)]
struct Flags {
    exact: bool,
    rare: bool,
    bad: bool,
    mask: u16,
}

#[derive(Clone, Copy)]
enum Category {
    Rare,
    Bad,
    Good,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Lane {
    Fold,
    Keep,
}

#[derive(Clone, Copy)]
struct Form {
    lane: Lane,
    flags: u8,
    mask: u16,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Rating {
    Banned,
    Rare,
    Good,
    Local,
    Missing,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Kind {
    Good,
    Rare,
    Local,
    Bad,
}

impl Kind {
    pub(super) const fn accepted(self) -> bool {
        matches!(self, Self::Good | Self::Rare)
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Rare => "rare",
            Self::Local => "local",
            Self::Bad => "bad",
        }
    }
}

impl Personal {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let text = core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        if text.starts_with('\u{feff}') {
            return Err(Error::Unsupported);
        }
        let regions = region_table(text)?;
        let mut personal = Self {
            good: Dictionary::new(PERSONAL_AFF, EMPTY_DIC)
                .map_err(|_| Error::Invalid)?,
            rare: Dictionary::new(PERSONAL_AFF, EMPTY_DIC)
                .map_err(|_| Error::Invalid)?,
            intrinsic: Dictionary::new(PERSONAL_AFF, EMPTY_DIC)
                .map_err(|_| Error::Invalid)?,
            forms: BTreeMap::new(),
            regions,
            warnings: Vec::new(),
        };
        let mut seen_word = false;
        for (index, raw) in text.lines().enumerate() {
            seen_word |= personal.add_line(raw, seen_word, index as u64 + 1)?;
        }
        Ok(personal)
    }

    pub(super) fn warnings(&self) -> &[u64] {
        &self.warnings
    }

    pub(super) fn classify(
        &self,
        word: &str,
        region: &str,
        base: &Dictionary,
    ) -> (Kind, bool) {
        let selected = self
            .regions
            .iter()
            .position(|name| name.as_slice() == region.as_bytes());
        let known = region.is_empty() || selected.is_some();
        if self.intrinsic.check(word) {
            return (Kind::Good, known);
        }
        let kind = nearest_forms(&self.forms, word).map_or_else(
            || super::base_kind(base, word),
            |forms| {
                let accepted = needs_base(forms, selected) && base.check(word);
                annotated(resolve(forms, selected, accepted))
            },
        );
        (kind, known)
    }

    pub(super) fn suggest(
        &self,
        word: &str,
        region: &str,
        base: &Dictionary,
    ) -> Vec<String> {
        let mut found = Vec::new();
        base.suggest(word, &mut found);
        for dict in [&self.good, &self.rare] {
            let mut added = Vec::new();
            dict.suggest(word, &mut added);
            found.extend(added);
        }
        self.select_candidates(found, region, base)
    }

    fn select_candidates(
        &self,
        raw: Vec<String>,
        region: &str,
        base: &Dictionary,
    ) -> Vec<String> {
        let mut found = Vec::new();
        for candidate in raw {
            self.select_candidate(candidate, region, base, &mut found);
        }
        let mut seen = BTreeSet::new();
        found.retain(|item| seen.insert(item.clone()));
        found
    }

    fn select_candidate(
        &self,
        candidate: String,
        region: &str,
        base: &Dictionary,
        found: &mut Vec<String>,
    ) {
        if self.classify(&candidate, region, base).0.accepted() {
            found.push(candidate);
            return;
        }
        let upper = candidate.to_uppercase();
        let lower = candidate.to_lowercase();
        let recovered = self.forms.iter().filter(|(word, forms)| {
            forms.iter().any(|form| form.flags & BANNED == 0)
                && self.classify(word, region, base).0.accepted()
                && (word.to_uppercase() == upper
                    || word.to_lowercase() == lower)
        });
        found.extend(recovered.map(|(word, _)| word.clone()));
    }

    fn add_line(
        &mut self,
        line: &str,
        seen_word: bool,
        number: u64,
    ) -> Result<bool, Error> {
        if line.trim().is_empty() || line.starts_with('#') {
            return Ok(false);
        }
        if line.starts_with('/') {
            self.header(line, seen_word, number)?;
            return Ok(false);
        }
        let (word, flags) = entry(line, self.regions.len())?;
        let bits = word_flags(&flags);
        let caps = case::flags(word);
        let keep = flags.exact || caps == KEEP;
        let form = Form {
            lane: if keep { Lane::Keep } else { Lane::Fold },
            flags: bits | if keep { 0 } else { caps },
            mask: if flags.mask == 0 { ALL_REGIONS } else { flags.mask },
        };
        self.add_form(word, form)?;
        if !flags.exact {
            let folded = Form { lane: Lane::Fold, flags: bits | caps, ..form };
            self.add_aliases(word, folded)?;
        }
        Ok(true)
    }

    fn add_form(&mut self, word: &str, form: Form) -> Result<(), Error> {
        let dict = match category(form.flags) {
            Category::Good => Some(&mut self.good),
            Category::Rare => Some(&mut self.rare),
            Category::Bad => None,
        };
        if let Some(dict) = dict {
            dict.add(&dictionary_entry(word)).map_err(|_| Error::Invalid)?;
        }
        merge_form(&mut self.forms, word, form);
        Ok(())
    }

    fn add_aliases(&mut self, word: &str, form: Form) -> Result<(), Error> {
        if let Some(title) = case::title(word) {
            self.add_alias(word, &title, form)?;
        }
        if let Some(upper) = case::upper(word) {
            self.add_alias(word, &upper, form)?;
        }
        Ok(())
    }

    fn add_alias(
        &mut self,
        original: &str,
        alias: &str,
        form: Form,
    ) -> Result<(), Error> {
        if alias != original && alias.len() <= spellbook::MAX_WORD_LEN {
            self.add_form(alias, form)?;
        }
        Ok(())
    }

    fn header(
        &mut self,
        line: &str,
        seen_word: bool,
        number: u64,
    ) -> Result<(), Error> {
        if line == "/encoding=utf-8" && !seen_word {
            return Ok(());
        }
        if line.starts_with("/regions=") {
            return Ok(());
        }
        if line.starts_with("/encoding=") {
            return Err(Error::Unsupported);
        }
        self.warnings.push(number);
        Ok(())
    }
}

fn dictionary_entry(word: &str) -> String {
    let mut stem = String::from(word);
    // A trailing backslash would escape the appended /K separator.
    if !word.ends_with('\\') {
        stem.push_str("/K");
    }
    stem
}

const fn category(flags: u8) -> Category {
    if flags & BANNED != 0 {
        Category::Bad
    } else if flags & RARE != 0 {
        Category::Rare
    } else {
        Category::Good
    }
}

const fn word_flags(flags: &Flags) -> u8 {
    let mut bits = 0;
    if flags.mask != 0 {
        bits |= REGION;
    }
    if flags.rare {
        bits |= RARE;
    }
    if flags.bad {
        bits |= BANNED;
    }
    if flags.exact {
        bits |= FIXED;
    }
    bits
}

fn needs_base(forms: &[Form], selected: Option<usize>) -> bool {
    let Some(bit) = selected else {
        return false;
    };
    forms.iter().any(|form| {
        form.flags & (BANNED | REGION) == REGION && form.mask & (1 << bit) == 0
    })
}

const fn annotated(rating: Rating) -> Kind {
    match rating {
        Rating::Banned | Rating::Missing => Kind::Bad,
        Rating::Rare => Kind::Rare,
        Rating::Good => Kind::Good,
        Rating::Local => Kind::Local,
    }
}

fn resolve(
    forms: &[Form],
    selected: Option<usize>,
    base_accepts: bool,
) -> Rating {
    let mut result = Rating::Missing;
    for lane in [Lane::Fold, Lane::Keep] {
        result = resolve_pass(forms, lane, selected, base_accepts, result);
    }
    result
}

fn resolve_pass(
    forms: &[Form],
    lane: Lane,
    selected: Option<usize>,
    base_accepts: bool,
    mut result: Rating,
) -> Rating {
    for form in forms.iter().filter(|form| form.lane == lane) {
        result = result.min(rating(*form, selected, base_accepts));
        // Good ends this pass, retaining the result for the next pass.
        if result == Rating::Good {
            break;
        }
    }
    result
}

fn rating(form: Form, selected: Option<usize>, base_accepts: bool) -> Rating {
    if form.flags & BANNED != 0 {
        return Rating::Banned;
    }
    if form.flags & REGION != 0 {
        let matches = selected.is_none_or(|bit| form.mask & (1 << bit) != 0);
        // Word queries preserve base acceptance before pass selection.
        return if matches || base_accepts {
            Rating::Good
        } else {
            Rating::Local
        };
    }
    if form.flags & RARE != 0 { Rating::Rare } else { Rating::Good }
}

fn nearest_forms<'a>(
    forms: &'a BTreeMap<String, Vec<Form>>,
    mut word: &str,
) -> Option<&'a [Form]> {
    loop {
        if let Some(found) = forms.get(word) {
            return Some(found);
        }
        word = word.strip_suffix('.')?;
    }
}

fn region_table(text: &str) -> Result<Vec<[u8; 2]>, Error> {
    let mut found = None;
    for line in text.lines() {
        let Some(names) = line.strip_prefix("/regions=") else {
            continue;
        };
        let pairs = region_pairs(names)?;
        if found.replace(pairs).is_some() {
            return Err(Error::Invalid);
        }
    }
    Ok(found.unwrap_or_default())
}

fn region_pairs(names: &str) -> Result<Vec<[u8; 2]>, Error> {
    if names.len() < 2 || names.len() > 18 || !names.len().is_multiple_of(2) {
        return Err(Error::Invalid);
    }
    let pairs: Vec<_> = names
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            [pair[0].to_ascii_lowercase(), pair[1].to_ascii_lowercase()]
        })
        .collect();
    if !valid_pairs(&pairs) {
        return Err(Error::Invalid);
    }
    Ok(pairs)
}

fn merge_form(forms: &mut BTreeMap<String, Vec<Form>>, word: &str, form: Form) {
    let records = forms.entry(String::from(word)).or_default();
    let key = (form.lane, form.flags);
    match records.binary_search_by_key(&key, |old| (old.lane, old.flags)) {
        Ok(index) => records[index].mask |= form.mask,
        Err(index) => records.insert(index, form),
    }
}

fn valid_pairs(pairs: &[[u8; 2]]) -> bool {
    let mut seen = BTreeSet::new();
    for pair in pairs {
        if !pair.iter().all(u8::is_ascii_lowercase) || !seen.insert(*pair) {
            return false;
        }
    }
    true
}

fn entry(line: &str, regions: usize) -> Result<(&str, Flags), Error> {
    let (word, flag) = match line.rsplit_once('/') {
        Some((word, flag)) => (word, flags(flag, regions)?),
        None => (line, Flags::default()),
    };
    if word.is_empty() {
        return Err(Error::Invalid);
    }
    if word.len() > spellbook::MAX_WORD_LEN {
        return Err(Error::NoSpace);
    }
    if word.chars().any(|ch| ch.is_whitespace() || ch.is_control() || ch == '/')
    {
        return Err(Error::Unsupported);
    }
    Ok((word, flag))
}

fn flags(text: &str, regions: usize) -> Result<Flags, Error> {
    if text.is_empty() {
        return Err(Error::Invalid);
    }
    let mut flags = Flags::default();
    for ch in text.chars() {
        if ('1'..='9').contains(&ch) {
            add_region_flag(ch, regions, &mut flags.mask)?;
            continue;
        }
        let place = match ch {
            '=' => &mut flags.exact,
            '?' => &mut flags.rare,
            '!' => &mut flags.bad,
            _ => return Err(Error::Invalid),
        };
        if *place {
            return Err(Error::Invalid);
        }
        *place = true;
    }
    Ok(flags)
}

const fn add_region_flag(
    ch: char,
    regions: usize,
    mask: &mut u16,
) -> Result<(), Error> {
    let index = ch as usize - '1' as usize;
    if index >= regions || *mask & (1 << index) != 0 {
        return Err(Error::Invalid);
    }
    *mask |= 1 << index;
    Ok(())
}
