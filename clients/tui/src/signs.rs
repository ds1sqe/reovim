//! Retained gutter marks; providers never execute Git during drawing.

use alloc::{collections::BTreeMap, vec::Vec};
use reovim_client_api::{looks, width};
use reovim_kernel_interface::{Calls, Error, Handle, Rd};
use reovim_sdk::sgr;

use crate::{Frame, Tui, view_options};

impl Tui {
    pub(super) fn signs(&self, (from, to): (usize, usize)) -> Vec<looks::Sign> {
        let Some(laid) = &self.laid else { return Vec::new() };
        let range =
            looks::Range { from: crate::as64(from), to: crate::as64(to) };
        let mut found = BTreeMap::new();
        for &(rd, h) in &laid.looks {
            self.collect_signs(rd, h, &range, &mut found);
        }
        found.into_values().collect()
    }

    fn collect_signs(
        &self,
        rd: Rd,
        h: Handle,
        range: &looks::Range,
        found: &mut BTreeMap<u64, looks::Sign>,
    ) {
        let own = self.ctx();
        let mut ctx: &dyn Calls = &own;
        let signs = match looks::Call(&mut ctx, h).signs(range.clone()) {
            Ok(signs) => signs,
            Err(Error::Unsupported) => return,
            Err(error) => return self.grumbled(rd, error),
        };
        let line =
            |at| view_options::line_at(self.text(), crate::at_of(at)) - 1;
        let first = line(range.from) as u64;
        let last = line(range.to) as u64;
        let signs = signs
            .into_iter()
            .filter(|sign| sign.line >= first && sign.line <= last)
            .collect();
        merge(found, signs);
    }
}

fn merge(found: &mut BTreeMap<u64, looks::Sign>, signs: Vec<looks::Sign>) {
    for sign in signs.into_iter().filter(valid) {
        let prior = found.get(&sign.line);
        if prior.is_none_or(|prior| sign.priority > prior.priority) {
            found.insert(sign.line, sign);
        }
    }
}

fn valid(sign: &looks::Sign) -> bool {
    let mut chars = sign.glyph.chars();
    chars.next().is_some_and(|c| !c.is_control() && width(c) == 1)
        && chars.next().is_none()
}

pub fn shown(value: &str, any: bool) -> bool {
    value == "yes" || value == "auto" && any
}

pub fn paint(
    frame: &mut Frame,
    row: usize,
    sign: Option<&looks::Sign>,
    theme: &sgr::Theme,
) {
    let glyph = sign.map_or(" ", |sign| sign.glyph.as_str());
    let meaning = sign.map_or(sgr::NUMBER, |sign| sign.look);
    view_options::prefix(frame, row, glyph, meaning, theme);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_valid_glyphs_compete_and_equal_priority_keeps_discovery_order() {
        let mark = |glyph: &str, priority| looks::Sign {
            line: 0,
            glyph: glyph.into(),
            look: sgr::GREEN,
            priority,
        };
        let mut found = BTreeMap::new();
        merge(&mut found, alloc::vec![mark("+", 3), mark("~", 3)]);
        assert_eq!(found[&0].glyph, "+");
        merge(&mut found, alloc::vec![mark("\n", 5), mark("界", 6)]);
        assert_eq!(found[&0].glyph, "+");
        merge(&mut found, alloc::vec![mark("_", 4)]);
        assert_eq!(found[&0].glyph, "_");
        assert!(shown("yes", false));
        assert!(shown("auto", true));
        assert!(!shown("auto", false));
        assert!(!shown("no", true));
    }
}
