//! What an uppercase name adds to a register, and what a put reads.

use super::{Kind, Register, Vim};

impl Vim {
    /// `taken` onto register `name`: lines on their own line, and
    /// chars or a block straight after chars. As nvim, only lines
    /// change what kind the register is.
    pub(crate) fn append(&mut self, name: char, taken: &Register) {
        let Some(entry) = self.registers.get_mut(&name) else {
            self.registers.insert(name, taken.clone());
            return;
        };
        if entry.kind != Kind::Char || taken.kind == Kind::Line {
            entry.text.push('\n');
        }
        entry.text.push_str(&taken.text);
        if taken.kind == Kind::Line {
            entry.kind = Kind::Line;
        }
    }

    /// The register a put reads: the one `"x` named, else the unnamed;
    /// `None` for the clipboard, which the tui must bring.
    pub(crate) fn fetch(&mut self) -> Option<Register> {
        match self.pending.register.take() {
            // `.` puts what the clipboard gave the last time.
            Some('+' | '*') if self.repeat.replaying => {
                Some(self.last_clip.clone())
            }
            Some('+' | '*') => None,
            Some('_') => Some(Register::default()),
            Some(name @ ('a'..='z' | 'A'..='Z' | '0'..='9' | '-')) => {
                let name = name.to_ascii_lowercase();
                Some(self.registers.get(&name).cloned().unwrap_or_default())
            }
            _ => Some(self.register.clone().unwrap_or_default()),
        }
    }

    /// Whether the register a put reads was never written.
    pub(crate) fn is_unfilled(&self) -> bool {
        match self.pending.register {
            Some('+' | '*' | '_') => false,
            None | Some('"') => self.register.is_none(),
            Some(name) => {
                !self.registers.contains_key(&name.to_ascii_lowercase())
            }
        }
    }
}
