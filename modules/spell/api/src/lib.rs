#![no_std]
#![forbid(unsafe_code)]
//! Source-backed spelling declarations for a parsed Hunspell language.

extern crate alloc;

use reovim_sdk::declare;

declare! {
    /// Load authorized UTF-8 Hunspell sources. The returned Resource is
    /// `/module/spell/<lang>`. A duplicate name is Busy; malformed data is
    /// Invalid; a source changing during load is Stale. No failure publishes
    /// a partial language. Language names start with an ASCII letter, then
    /// contain only ASCII letters, digits, `_` or `-`, at most 16 bytes.
    ///
    /// With a WRITE handle to the opener and authorized dictionary Resources:
    ///
    /// ```no_run
    /// use reovim_spell_api::spell_open::{Call, Load};
    /// # use reovim_kernel_interface::{Calls, Error, Handle, Rd};
    /// # fn load(mut ctx: &dyn Calls, opener: Handle, aff: Rd, dic: Rd)
    /// # -> Result<Rd, Error> {
    /// let pair = Load { lang: "en".into(), aff, dic };
    /// Call(&mut ctx, opener).load(pair)
    /// # }
    /// ```
    api spell_open ver 1 {
        0 load(args: Load) -> Rd: WRITE;
    }
    record Load { lang: utf8(16), aff: Rd, dic: Rd }
}

declare! {
    /// Load a UTF-8 Hunspell pair and one authorized Neovim personal-list
    /// snapshot in one transaction. The list is read only and bounded to
    /// 1 MiB. Valid `/regions=` headers and numbered entries are retained
    /// for spell_query/1. Unknown directives are ignored; successful loads
    /// may report warnings through spell_format/1 on the returned Resource.
    ///
    /// Include a personal-list Resource when loading the pair:
    ///
    /// ```no_run
    /// use reovim_spell_api::spell_personal::{Call, Load};
    /// # use reovim_kernel_interface::{Calls, Error, Handle, Rd};
    /// # fn load(mut ctx: &dyn Calls, opener: Handle,
    /// #         aff: Rd, dic: Rd, personal: Rd) -> Result<Rd, Error> {
    /// let sources = Load { lang: "en".into(), aff, dic, personal };
    /// Call(&mut ctx, opener).load(sources)
    /// # }
    /// ```
    api spell_personal ver 1 {
        0 load(args: Load) -> Rd: WRITE;
    }
    record Load {
        lang: utf8(16),
        aff: Rd,
        dic: Rd,
        personal: Rd,
    }
}

declare! {
    /// Check and suggest using one already loaded language. Words have at
    /// most 360 UTF-8 bytes; a larger wire input is Invalid rather than
    /// reported misspelled. At most 16 suggestions are returned, each at
    /// most 360 bytes. `truncated` reports any omitted suggestion.
    ///
    /// On a READ handle for a language containing `receive`:
    ///
    /// ```no_run
    /// use reovim_spell_api::spell::Call;
    /// # use reovim_kernel_interface::{Calls, Error, Handle};
    /// # fn check(mut ctx: &dyn Calls, language: Handle) -> Result<(), Error> {
    /// let mut words = Call(&mut ctx, language);
    /// assert!(words.check("receive".into())?);
    /// let fixes = words.suggest("recieve".into())?;
    /// assert!(fixes.items.iter().any(|word| word == "receive"));
    /// # Ok(()) }
    /// ```
    api spell ver 1 {
        0 check(word: utf8(360)) -> bool: READ;
        1 suggest(word: utf8(360)) -> Suggestions: READ;
    }
    record Suggestions { items: [utf8(360); 16], truncated: bool }
}

declare! {
    /// Classify and suggest one word for an explicit personal-list region.
    /// An empty region selects the union. A nonempty region is two lowercase
    /// ASCII letters; an unknown region uses the union and reports
    /// `region_known=false`. `kind` is good, rare, local or bad. A base-only
    /// language reports only good or bad because Hunspell check is Boolean.
    /// Word and suggestion bounds are the same as spell/1.
    ///
    /// For a personal list with `/regions=usca` and `localword/1`:
    ///
    /// ```no_run
    /// use reovim_spell_api::spell_query::{Call, Query};
    /// # use reovim_kernel_interface::{Calls, Error, Handle};
    /// # fn check(mut ctx: &dyn Calls, language: Handle) -> Result<(), Error> {
    /// let query = Query { word: "localword".into(), region: "ca".into() };
    /// let found = Call(&mut ctx, language).classify(query)?;
    /// assert!(found.region_known);
    /// assert_eq!(found.kind, "local");
    /// # Ok(()) }
    /// ```
    api spell_query ver 1 {
        0 classify(query: Query) -> Classified: READ;
        1 suggest(query: Query) -> QuerySuggestions: READ;
    }
    record Query { word: utf8(360), region: utf8(2) }
    record Classified { kind: utf8(8), region_known: bool }
    record QuerySuggestions {
        items: [utf8(360); 16], truncated: bool, region_known: bool
    }
}

declare! {
    /// Read immutable format warnings from one loaded language. Unknown
    /// personal-list directives each produce one `ignored-directive` warning
    /// with a one-based physical line number, in source order. Base-only and
    /// clean personal loads have none. `first` is a zero-based record offset;
    /// equal to the warning count returns empty/end, larger or unrepresentable
    /// offsets are Invalid. Each page has at most 32 warnings; `next=0` means
    /// end, otherwise pass `next` as the following `first`.
    ///
    /// Retrieve the first warning for a list starting with an unknown header:
    ///
    /// ```no_run
    /// use reovim_spell_api::spell_format::Call;
    /// # use reovim_kernel_interface::{Calls, Error, Handle};
    /// # fn check(mut ctx: &dyn Calls, language: Handle) -> Result<(), Error> {
    /// let page = Call(&mut ctx, language).warnings(0)?;
    /// let warning = &page.items[0];
    /// assert_eq!((warning.line, warning.code.as_str()),
    ///            (1, "ignored-directive"));
    /// # Ok(()) }
    /// ```
    api spell_format ver 1 {
        0 warnings(first: u64) -> Warnings: READ;
    }
    record Warning { line: u64, code: utf8(32) }
    record Warnings { items: [Warning; 32], next: u64 }
}
