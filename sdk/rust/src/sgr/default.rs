//! Default RGB looks captured from nvim v0.12.6 with `nvim_get_hl`.
//! Normal foreground/background use the terminal default fields.
//! Rainbow slots use the Tokyonight night palette.

use crate::look;

pub(super) fn capture(name: &str) -> Option<u64> {
    Some(match name {
        "attribute"
        | "boolean"
        | "character"
        | "constant"
        | "module"
        | "number"
        | "operator"
        | "punctuation"
        | "punctuation.bracket"
        | "punctuation.delimiter"
        | "type"
        | "variable"
        | "variable.member"
        | "variable.parameter" => look::fg(look::DEFAULT),
        "attribute.builtin"
        | "character.special"
        | "comment.note"
        | "constant.builtin"
        | "constructor"
        | "function"
        | "function.builtin"
        | "markup.list"
        | "markup.quote"
        | "markup.raw"
        | "markup.raw.block"
        | "module.builtin"
        | "punctuation.special"
        | "string.escape"
        | "string.regexp"
        | "string.special"
        | "tag"
        | "tag.builtin"
        | "type.builtin"
        | "variable.builtin"
        | "variable.parameter.builtin" => look::fg(look::rgb(140, 248, 247)),
        "comment" => look::fg(look::rgb(155, 158, 164)),
        "comment.error" => look::fg(look::rgb(255, 192, 185)),
        "comment.todo" | "keyword" | "label" | "markup.heading" => {
            look::BOLD | look::fg(look::DEFAULT)
        }
        "comment.warning" => look::fg(look::rgb(252, 224, 148)),
        "conceal" | "none" | "nospell" | "spell" => 0,
        "markup.italic" => look::ITALIC,
        "markup.link" | "string.special.url" => look::UNDERLINE,
        "markup.strikethrough" => look::STRIKE,
        "markup.strong" => look::BOLD,
        "property" => look::fg(look::rgb(166, 219, 255)),
        "string" => look::fg(look::rgb(179, 246, 192)),
        _ => return None,
    })
}

pub(super) fn meaning(id: u64) -> Option<u64> {
    Some(match id {
        super::DIAGNOSTIC_ERROR
        | super::DIAGNOSTIC_WARNING
        | super::DIAGNOSTIC_INFORMATION
        | super::DIAGNOSTIC_HINT
        | super::LINK => look::UNDERLINE,
        super::SELECTION | super::COLORCOLUMN => {
            look::bg(look::rgb(79, 82, 88))
        }
        super::MATCH => {
            look::fg(look::rgb(238, 241, 248)) | look::bg(look::rgb(107, 83, 0))
        }
        super::INCSEARCH => {
            look::fg(look::rgb(7, 8, 13)) | look::bg(look::rgb(252, 224, 148))
        }
        super::FOLDED => {
            look::fg(look::rgb(155, 158, 164)) | look::bg(look::rgb(7, 8, 13))
        }
        super::FOLD_COLUMN | super::WHITESPACE | super::NUMBER => {
            look::fg(look::rgb(79, 82, 88))
        }
        super::HEADING => look::BOLD | look::fg(look::DEFAULT),
        super::EMPHASIS => look::ITALIC,
        super::STRONG | super::NUMBER_CURRENT | super::PANEL_TITLE => {
            look::BOLD
        }
        super::CODE | super::QUOTE | super::RULE | super::FENCE => {
            look::fg(look::rgb(140, 248, 247))
        }
        super::CURSORLINE => look::bg(look::rgb(44, 46, 51)),
        super::PICKER_SELECTION => {
            look::INVERSE | look::fg(look::DEFAULT) | look::bg(look::DEFAULT)
        }
        super::NORMAL | super::MINIBUFFER => {
            look::fg(look::DEFAULT) | look::bg(look::DEFAULT)
        }
        super::STATUSLINE => {
            look::fg(look::DEFAULT) | look::bg(look::rgb(79, 82, 88))
        }
        super::BUFFERLINE => {
            look::fg(look::rgb(196, 198, 205)) | look::bg(look::rgb(44, 46, 51))
        }
        super::BUFFERLINE_CURRENT => {
            look::BOLD | look::fg(look::DEFAULT) | look::bg(look::DEFAULT)
        }
        super::NOTIFICATION | super::WHICHKEY => {
            look::fg(look::DEFAULT) | look::bg(look::rgb(7, 8, 13))
        }
        super::PANEL_BACKGROUND => {
            look::fg(look::rgb(214, 216, 222)) | look::bg(look::rgb(16, 17, 22))
        }
        super::PICKER => {
            look::fg(look::DEFAULT) | look::bg(look::rgb(44, 46, 51))
        }
        super::MARKER => look::HIDDEN,
        super::RAINBOW1 => look::fg(look::rgb(122, 162, 247)),
        super::RAINBOW2 => look::fg(look::rgb(187, 154, 247)),
        super::RAINBOW3 => look::fg(look::rgb(125, 207, 255)),
        super::RAINBOW4 => look::fg(look::rgb(158, 206, 106)),
        super::RAINBOW5 => look::fg(look::rgb(255, 158, 100)),
        super::RAINBOW6 => look::fg(look::rgb(224, 175, 104)),
        _ => return None,
    })
}
