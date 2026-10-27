//! Retained gutter marks; providers never execute Git during drawing.

use alloc::{collections::BTreeMap, format, vec::Vec};
use reovim_client_api::{looks, width};
use reovim_kernel_interface::{Calls, Error, Handle, Rd};
use reovim_sdk::sgr;

use crate::{Frame, Tui, view_options};

impl Tui {
    pub(super) fn signs(&self, (from, to): (usize, usize)) -> Vec<looks::Sign> {
        let Some(laid) = &self.laid else { return Vec::new() };
        let range = looks::Range {
            window: self.pane.window,
            from: crate::as64(from + self.origin()),
            to: crate::as64(to + self.origin()),
        };
        let mut found = Vec::new();
        for &(rd, h) in &laid.looks {
            self.collect_signs(rd, h, &range, &mut found);
        }
        found
    }

    fn collect_signs(
        &self,
        rd: Rd,
        h: Handle,
        range: &looks::Range,
        found: &mut Vec<looks::Sign>,
    ) {
        let own = self.ctx();
        let mut ctx: &dyn Calls = &own;
        let signs = match looks::Call(&mut ctx, h).signs(range.clone()) {
            Ok(signs) => signs,
            Err(Error::Unsupported) => return,
            Err(error) => return crate::grumbled(&self.ctx(), rd, error),
        };
        let line = |at| {
            view_options::line_at(self.text(), self.local_at(at))
                + self.first_line()
                - 1
        };
        let first = line(range.from) as u64;
        let last = line(range.to) as u64;
        found.extend(
            signs
                .into_iter()
                .filter(|sign| sign.line >= first && sign.line <= last)
                .filter(valid),
        );
    }
}

pub fn selected(signs: Vec<looks::Sign>) -> Vec<looks::Sign> {
    let mut found = BTreeMap::new();
    merge(&mut found, signs);
    found.into_values().collect()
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

pub fn in_number(
    values: &reovim_client_api::chrome::view_options::Values,
) -> bool {
    values.signcolumn == "number" && (values.number || values.relativenumber)
}

pub fn shown(
    values: &reovim_client_api::chrome::view_options::Values,
    any: bool,
) -> bool {
    values.signcolumn == "yes"
        || any
            && (values.signcolumn == "auto"
                || values.signcolumn == "number" && !in_number(values))
}

pub fn number(
    frame: &mut Frame,
    row: usize,
    sign: &looks::Sign,
    width: usize,
    theme: &sgr::Theme,
) {
    if width == 0 {
        return;
    }
    let left = width.saturating_sub(3);
    let label = format!(
        "{}{}{}",
        " ".repeat(left),
        sign.glyph,
        " ".repeat(width - left - 1)
    );
    view_options::prefix(frame, row, &label, sign.look, theme);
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
            until: 0,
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
        let mut values = reovim_client_api::chrome::view_options::Values {
            signcolumn: "yes".into(),
            ..Default::default()
        };
        assert!(shown(&values, false));
        values.signcolumn = "auto".into();
        assert!(shown(&values, true));
        assert!(!shown(&values, false));
        values.signcolumn = "no".into();
        assert!(!shown(&values, true));
    }

    #[test]
    fn number_mode_reuses_numbers_and_otherwise_uses_auto() {
        use reovim_client_api::chrome::view_options::Values;
        for (number, relativenumber) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let values = Values {
                signcolumn: "number".into(),
                number,
                relativenumber,
                ..Values::default()
            };
            assert_eq!(in_number(&values), number || relativenumber);
            assert_eq!(shown(&values, true), !number && !relativenumber);
            assert!(!shown(&values, false));
            number_widths(&values);
        }
    }

    fn number_widths(values: &reovim_client_api::chrome::view_options::Values) {
        let expected: usize = if in_number(values) { 4 } else { 1 };
        for columns in [1, 2, 4, 80] {
            assert_eq!(
                view_options::gutter_width(
                    values,
                    3,
                    columns,
                    shown(values, true)
                ),
                expected.min(columns - 1)
            );
        }
    }
}
