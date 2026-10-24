//! Shell line and completion menu, with no owner callbacks held.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::{Key, chrome::prompt::Completion};
use reovim_client_sh::{Act, Line};
use reovim_kernel_interface::Error;

pub fn start(text: &str, cursor: usize, cols: u64) -> u64 {
    let room = usize::try_from(cols.saturating_sub(1)).unwrap_or(usize::MAX);
    let mut width = 0;
    let mut from = cursor;
    for (at, c) in text[..cursor].char_indices().rev() {
        width += reovim_client_api::width(c);
        if width > room {
            break;
        }
        from = at;
    }
    from as u64
}

#[derive(Clone, Default)]
pub struct Editing {
    pub line: Line,
    menu: Option<Menu>,
}

#[derive(Clone)]
struct Menu {
    from: usize,
    candidates: Vec<String>,
    form: String,
    at: usize,
}

impl Editing {
    pub fn begin(&mut self, text: &str) {
        self.line.put(0, text);
        self.menu = None;
    }

    pub fn key(&mut self, key: Key) -> Act {
        if matches!(key, Key::Esc | Key::Alt(_))
            || (key == Key::Backspace && self.line.text().is_empty())
        {
            return Act::Quit;
        }
        if self.menu.is_some() && matches!(key, Key::Tab | Key::Ctrl('p')) {
            self.cycle(key == Key::Tab);
            return Act::Redraw;
        }
        self.menu = None;
        self.line.key(if key == Key::Ctrl('j') { Key::Enter } else { key })
    }

    pub fn offer(&mut self, completion: Completion) -> Result<(), Error> {
        let from =
            usize::try_from(completion.from).map_err(|_| Error::Invalid)?;
        if completion.text.len() > 4096
            || !completion.text.is_char_boundary(from)
            || completion.candidates.iter().any(|word| {
                from + word.len() + usize::from(!word.ends_with('/')) > 4096
            })
        {
            return Err(Error::Invalid);
        }
        self.line.put(0, &completion.text);
        if completion.candidates.is_empty() {
            return Ok(());
        }
        let clear = completion.candidates.len() == 1
            && (from != 0 || completion.candidates[0].ends_with('/'));
        self.menu = Some(Menu {
            from,
            candidates: completion.candidates,
            form: completion.form,
            at: 0,
        });
        self.take();
        if clear {
            self.menu = None;
        }
        Ok(())
    }

    fn cycle(&mut self, forward: bool) {
        let Some(menu) = &mut self.menu else { return };
        let count = menu.candidates.len();
        let step = if forward { 1 } else { count - 1 };
        menu.at = (menu.at + step) % count;
        self.take();
    }

    fn take(&mut self) {
        let Some(menu) = &self.menu else { return };
        let word = &menu.candidates[menu.at];
        let end = if word.ends_with('/') { "" } else { " " };
        self.line.put(menu.from, &format!("{word}{end}"));
    }

    pub fn render(&self, prompt: &str) -> (String, usize) {
        let (mut text, column) = self.line.render(prompt);
        let cursor = text
            .char_indices()
            .nth(usize::from(column))
            .map_or(text.len(), |(at, _)| at);
        if let Some(menu) = &self.menu {
            text.push_str("  ");
            text.push_str(&menu.render());
        }
        (text, cursor)
    }
}

impl Menu {
    fn render(&self) -> String {
        if self.candidates.len() == 1 && !self.form.is_empty() {
            return self.form.clone();
        }
        self.candidates
            .iter()
            .enumerate()
            .map(|(at, word)| self.word(at, word))
            .collect::<Vec<_>>()
            .join("  ")
    }

    fn word(&self, at: usize, word: &str) -> String {
        if at == self.at { format!("[{word}]") } else { String::from(word) }
    }
}
