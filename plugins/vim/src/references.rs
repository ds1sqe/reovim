//! Document references read from the current Buffer.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;

use reovim_client_api::reference;

use crate::{Effect, Mode, Register, Vim, Visual};

impl Vim {
    /// Add the whole addressed lines of the current draft in a Markdown fence.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"abc");
    /// assert_eq!(vim.fenced_point("a:1", (0, 0), "").unwrap(),
    ///            "a:1\n```\nabc\n```");
    /// ```
    ///
    /// # Errors
    /// A nonresident line cannot be quoted from the current draft window.
    pub fn fenced_point(
        &self,
        point: &str,
        (first, last): (usize, usize),
        language: &str,
    ) -> Result<String, &'static str> {
        let unavailable = "Selected lines are unavailable";
        let start = self.line_at(first).ok_or(unavailable)?;
        let end = self.line_end(self.line_at(last).ok_or(unavailable)?);
        let text = self.text().get(start..end).ok_or(unavailable)?;
        let longest = text
            .lines()
            .map(|row| {
                row.trim_start()
                    .bytes()
                    .take_while(|&byte| byte == b'`')
                    .count()
            })
            .max()
            .unwrap_or(0);
        let fence = "`".repeat(3.max(longest + 1));
        Ok(format!("{point}\n{fence}{language}\n{text}\n{fence}"))
    }

    /// Store a reference for local puts and send its text to the clipboard.
    /// A visual address restores the cursor to the start of the selection.
    ///
    /// ```
    /// use reovim_plugin_vim::{Kind, Register, Vim};
    /// let mut vim = Vim::default();
    /// let point = Register { text: "a:1".into(), kind: Kind::Char };
    /// vim.yank_point(point, false);
    /// assert_eq!(vim.stored('"'), "a:1");
    /// ```
    pub fn yank_point(&mut self, register: Register, visual: bool) -> Effect {
        if visual {
            self.reselect();
        }
        if visual && let Mode::Visual(kind) = self.mode {
            let start = self.selection_start(kind);
            self.leave_visual();
            self.go_clamped(start);
            self.window.want = self.wanted();
        }
        self.clipboard = Some(register.text.clone());
        self.register = Some(register);
        Effect::Moved
    }

    /// Markdown destination under the cursor, or its unresolved label.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"[read](notes.md)");
    /// assert_eq!(vim.link_at_cursor(), Some(Ok("notes.md")));
    /// ```
    #[must_use]
    pub fn link_at_cursor(&self) -> Option<Result<&str, &str>> {
        let (line, cursor) = self.reference_line();
        link(line, cursor, self.text())
    }

    /// Plain file reference at the cursor. `gF` also seeks the next name.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"notes.md:3.");
    /// assert_eq!(vim.plain_reference(false), Some("notes.md:3"));
    /// ```
    #[must_use]
    pub fn plain_reference(&self, seek: bool) -> Option<&str> {
        let (line, col) = self.reference_line();
        plain(line, col, seek)
    }

    /// The selected text and the place behind it, which `gF` takes for the
    /// name of a file. `None` when nothing is selected.
    ///
    /// ```
    /// use reovim_client_api::{NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Key, Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"a b:3 c");
    /// assert_eq!(vim.selected_reference(), None);
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// for key in "vll".chars() {
    ///     vim.key(keyed(Key::Char(key), origin::TYPED, &none));
    /// }
    /// assert_eq!(vim.selected_reference(), Some("a b:3"));
    /// ```
    #[must_use]
    pub fn selected_reference(&self) -> Option<&str> {
        let Mode::Visual(kind) = self.mode else { return None };
        let (from, mut to, _) = self.selection(kind);
        if kind == Visual::Line {
            to = self.line_end(to);
        }
        to += place_behind(&self.text()[to..]);
        let name = self.text()[from..to].trim_end_matches('\n');
        (!name.is_empty()).then_some(name)
    }

    /// Whether what is selected goes over a line's end.
    pub(crate) fn selects_lines(&self) -> bool {
        matches!(self.mode, Mode::Visual(_))
            && self.line_start(self.window.anchor)
                != self.line_start(self.window.cursor)
    }

    fn reference_line(&self) -> (&str, usize) {
        let cursor = self.window.cursor;
        let start = self.line_start(cursor);
        (&self.text()[start..self.line_end(cursor)], cursor - start)
    }
}

/// The bytes of the colon and the place that `rest` starts with. The name
/// before it is known, so a line counts whatever stands behind it.
fn place_behind(rest: &str) -> usize {
    let Some(tail) = rest.strip_prefix(':') else { return 0 };
    let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return 0;
    }
    1 + reference::place(tail).map_or(digits, |(_, place)| place.len())
}

fn plain(line: &str, col: usize, seek: bool) -> Option<&str> {
    if let Some(url) = web_link(line, col) {
        return Some(url);
    }
    let held = |c: char| c.is_alphanumeric() || "/.-_+,#$%~=:".contains(c);
    let quoted = line[col..].trim_start_matches(['`', '"', '\'', '(', '[']);
    let mut at = line.len() - quoted.len();
    let next = line[at..].find(held)?;
    if next > 0 && !seek {
        return None;
    }
    at += next;
    if at != col
        && let Some(url) = web_link(line, at)
    {
        return Some(url);
    }
    let start = line[..at].trim_end_matches(held).len();
    let stop = line[at..].find(|c| !held(c)).map_or(line.len(), |n| at + n);
    let name = line[start..stop].trim_end_matches(['.', ',', ':']);
    (!name.is_empty()).then_some(name)
}

fn web_link(line: &str, col: usize) -> Option<&str> {
    let stop = |c: char| c.is_whitespace() || "`'\"<>".contains(c);
    for (start, _) in line.match_indices("http").take_while(|(i, _)| *i <= col)
    {
        let tail = &line[start..];
        if !tail.starts_with("https://") && !tail.starts_with("http://") {
            continue;
        }
        let word = &tail[..tail.find(stop).unwrap_or(tail.len())];
        let url = word.trim_end_matches(['.', ',', ';', ':', ')', ']']);
        if col < start + url.len() {
            return Some(url);
        }
    }
    None
}

fn link<'a>(
    line: &'a str,
    col: usize,
    buffer: &'a str,
) -> Option<Result<&'a str, &'a str>> {
    for (start, _) in line.match_indices('[').take_while(|(i, _)| *i <= col) {
        let Some((end, target, reference)) = link_parts(&line[start..]) else {
            continue;
        };
        if col >= start + end {
            continue;
        }
        if reference {
            return Some(definition(buffer, target).ok_or(target));
        }
        return Some(Ok(target));
    }
    None
}

fn link_parts(link: &str) -> Option<(usize, &str, bool)> {
    let label = balanced(link, '[', ']')?;
    let tail = &link[label + 1..];
    let reference = tail.starts_with('[');
    let end = if reference {
        balanced(tail, '[', ']')?
    } else {
        balanced(tail, '(', ')')?
    };
    let target = &tail[1..end];
    let target = if reference && target.is_empty() {
        &link[1..label]
    } else if reference {
        target
    } else {
        destination(target)
    };
    Some((label + end + 2, target, reference))
}

fn balanced(text: &str, open: char, close: char) -> Option<usize> {
    if !text.starts_with(open) {
        return None;
    }
    let mut depth = 0;
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        escaped = ch == '\\';
        depth += usize::from(ch == open);
        depth -= usize::from(ch == close);
        if depth == 0 {
            return Some(i);
        }
    }
    None
}

fn destination(text: &str) -> &str {
    let text = text.trim();
    if let Some(path) = text.strip_prefix('<').and_then(|s| s.split_once('>')) {
        return path.0;
    }
    text.split_whitespace().next().unwrap_or("")
}

fn definition<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (key, target) =
            line.trim_start().strip_prefix('[')?.split_once("]:")?;
        key.eq_ignore_ascii_case(label).then(|| destination(target))
    })
}

/// One-based line of a Markdown heading, including duplicate slug suffixes.
///
/// ```
/// use reovim_plugin_vim::heading_line;
/// assert_eq!(heading_line("# A!\n# A\n", "a-1"), Some(2));
/// ```
#[must_use]
pub fn heading_line(text: &str, slug: &str) -> Option<usize> {
    let mut seen = BTreeMap::new();
    let mut fence = None;
    let mut rows = text.lines().enumerate().peekable();
    while let Some((i, line)) = rows.next() {
        let content = line.trim_start_matches(' ');
        if line.len() - content.len() > 3 || fenced(content, &mut fence) {
            continue;
        }
        let underline = rows.peek().map(|(_, line)| line.trim());
        let name = atx(content).or_else(|| setext(content, underline));
        if name.is_some_and(|name| unique_slug(name, &mut seen) == slug) {
            return Some(i + 1);
        }
    }
    None
}

fn fenced(line: &str, fence: &mut Option<(char, usize)>) -> bool {
    let first = line.chars().next().unwrap_or(' ');
    let count = line.chars().take_while(|&ch| ch == first).count();
    if let Some((marker, size)) = *fence {
        if marker == first && count >= size && line[count..].trim().is_empty() {
            *fence = None;
        }
        return true;
    }
    if matches!(first, '`' | '~') && count >= 3 {
        *fence = Some((first, count));
        return true;
    }
    false
}

fn atx(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches('#');
    if !(1..=6).contains(&(line.len() - rest.len()))
        || !(rest.is_empty() || rest.starts_with([' ', '\t']))
    {
        return None;
    }
    let title = rest.trim_end().trim_end_matches('#');
    Some(if title.ends_with([' ', '\t']) { title } else { rest }.trim())
}

fn setext<'a>(line: &'a str, next: Option<&str>) -> Option<&'a str> {
    let marker = next?.as_bytes().first()?;
    (matches!(marker, b'-' | b'=')
        && next?.bytes().all(|c| c == *marker)
        && !line.trim().is_empty())
    .then_some(line.trim())
}

fn unique_slug(name: &str, seen: &mut BTreeMap<String, usize>) -> String {
    let base: String = name
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect();
    let mut candidate = base.clone();
    while seen.contains_key(&candidate) {
        let count = seen.entry(base.clone()).or_default();
        *count += 1;
        candidate = format!("{base}-{count}");
    }
    seen.insert(candidate.clone(), 0);
    candidate
}

#[cfg(test)]
mod tests {
    use super::{heading_line, link, plain};

    #[test]
    fn punctuation_and_unicode_delimit_the_plain_name() {
        for tail in [".", ",", ";", ":", ")", "]", "`", "'", "\""] {
            let line = alloc::format!("→`two.md:3{tail}");
            assert_eq!(plain(&line, 4, false), Some("two.md:3"));
        }
        assert_eq!(plain("  note", 0, false), None);
        assert_eq!(plain("  note", 0, true), Some("note"));
        let url = "https://site.io/?a=one&b=two";
        assert_eq!(plain(url, url.len() - 1, false), Some(url));
    }

    #[test]
    fn link_spans_include_both_ends() {
        let line = "[a [b]](sub/(one).md)";
        for col in 0..line.len() {
            assert_eq!(link(line, col, ""), Some(Ok("sub/(one).md")));
        }
        assert_eq!(link("[a][Ref]", 7, "[ref]: n.md"), Some(Ok("n.md")));
        assert_eq!(link("[a][Ref]", 0, ""), Some(Err("Ref")));
        assert_eq!(link("[unfinished](", 0, ""), None);
    }

    #[test]
    fn headings_skip_fences_and_assign_unique_slugs_in_order() {
        let text = "```md\n# A\n```\n# A!\n# A-1\n# A\n## Ä B_c ##";
        assert_eq!(heading_line(text, "a"), Some(4));
        assert_eq!(heading_line(text, "a-2"), Some(6));
        assert_eq!(heading_line(text, "ä-b_c"), Some(7));
        assert_eq!(heading_line("Title\n=====\n", "title"), Some(1));
        assert_eq!(heading_line(text, "absent"), None);
    }
}
