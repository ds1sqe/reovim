//! Random keys on short texts: no key may end the engine, and the
//! edits it hands over must rebuild the text it shows.

mod common;

use std::collections::VecDeque;

use common::Vim;
use reovim_client_api::resolver::{Input, Reply};
use reovim_client_api::{NONE, keyboard::Press, origin, reply};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim::{Edit, Effect, Fed, Filled, Key, Want, ex_parts};
use reovim_search_api::search::Match;

/// Pieces of a text. Two newlines make an empty line, and nothing
/// adds a last newline that was not drawn.
const PIECES: &str = "a|b|aB|cd e|a.b|1 9|-7| |  |\t|\n|\n|\n|\n\n|é|界|\
    e\u{301}|\u{301}|\u{1f600}|(|)|()|{\n|}|[x]|<i>|\"|\"q r\"|'|`|. |.\n\n|\\|\
    {{{\n|{{{\n界|}}}|界\n\t界\n\té\n|\n\ta\n\tb\n";

/// What is typed at once, separated by blanks.
const KEYS: &[&str] = &[
    "2 3 4 9 12 0 2 3 h j k l l l w W b B e E ge gE 0 ^ $ $ gg G { } ( ) %",
    "+ - _ | 5| H M L <C-d> <C-u> <C-f> <C-b> <C-e> <C-y> zt zz zb",
    "fa Fa ta Ta fB t界 ; , * # n N /a<CR> ?b<CR> /<Esc> /b/e<CR> gn gN",
    "v v v V V <C-v> <C-v> o O gv gv <Esc> <Esc> <Esc> vl v$ v5l <C-v>jl",
    "d y c > <lt> gU gu g~ d y c > <lt> gU gu g~ = gq g? dd yy cc >> \
     <lt><lt> gUU guu g~~",
    "iw aw iW aW is as ip ap i( a( i[ a{ i{ i<lt> a<lt> i\" a\" i' a` it at \
     iw aw iW aW",
    "x X D C S s Y J gJ ~ . . . u u u <C-r> <C-r> p P p P gp gP rX r<CR> r界 \
     rb",
    "g? \"a \"b \"A \"_ \"1 \"- \"+ \"\" I A i a o O gI gi R <C-a> <C-x> & g& \
     ga g_",
    "X y é 界 \u{301} <Tab> <CR> <BS> <C-w> <C-u> <C-h> <C-t> <C-d> <C-o> \
     <C-r>a",
    "<C-n> <C-p> <C-v> <Left> <Right> <Up> <Down> <Home> <End> <Esc> <Esc>",
    "<Esc> <Esc> ma mb `a 'a `` '' `[ `] '<lt> `> `. <C-o> <C-i> g; g, d`a \
     y'b",
    "zf zo zc za zd zR zM zj zk zE zfj zfip zv zx zcj zcdj zMj zMk \
     zMkié<Down> zMkié<Down> zMkié<Down>",
    "<C-v>A<CR><Esc> <C-v>jA<CR> <C-v>I<CR><Esc> <C-v>c<CR><Esc> \
     <C-v>A<CR>x<Esc> R<CR><BS><Esc> i<Esc> i<Esc> a<Esc> . .",
    ": : ' ' , ; $ % . / ? \\ + - = <CR> <CR> <CR> :d<CR> :2,3d<CR> :$<CR> \
     :0<CR>",
    ":%s/b/\\r/g<CR> :s/$/é/<CR> :'<lt>,'>d<CR> :'<lt>,'>s/^/x/<CR> \
     :/b/d<CR> :&<CR>",
    "qa qa q @a @a @@ @: 3@a u",
];

struct Random(u64);

impl Random {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// A number under `n`.
    fn under(&mut self, n: usize) -> usize {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) % n as u64).unwrap()
    }

    fn of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.under(all.len())]
    }

    fn text(&mut self) -> String {
        let pieces: Vec<_> = PIECES.split('|').collect();
        (0..self.under(9)).map(|_| self.of(&pieces)).collect()
    }

    fn keys(&mut self, n: usize) -> Vec<&'static str> {
        let word = |_| {
            let group: Vec<_> = self.of(KEYS).split(' ').collect();
            self.of(&group)
        };
        (0..n).map(word).collect()
    }
}

/// The host's part: the queue, the clipboard, searches and history.
struct Host {
    vim: Vim,
    text: String,
    steps: Vec<String>,
    at: usize,
    queue: VecDeque<Input>,
}

impl Host {
    fn new(text: &str) -> Self {
        let text = text.to_string();
        let steps = vec![text.clone()];
        let mut vim = Vim::default();
        vim.opened(Rd(20), None, text.as_bytes(), 10, 0, None);
        vim.bind_window(Rd(1)).unwrap();
        if text.len() % 2 == 1 {
            vim.set("foldmethod=indent foldlevel=0");
        }
        while vim.advance_folds(Rd(1)).unwrap().pending {}
        Self { vim, text, steps, at: 0, queue: VecDeque::new() }
    }

    fn typed(&mut self, key: Key) {
        self.queue.push_back(coded(key.code(), origin::TYPED));
        // A macro may run itself without end.
        let mut left = 200;
        while let Some(input) = self.queue.pop_front().filter(|_| left > 0) {
            self.ran(input);
            left -= 1;
        }
        self.queue.clear();
    }

    fn ran(&mut self, input: Input) {
        let mut effect = self.vim.key(input);
        while let Some(next) = self.answer(effect) {
            effect = next;
        }
        let released = self.vim.released();
        self.first(released);
        if self.vim.rung() {
            self.queue.clear();
        }
        self.shown();
    }

    /// `inputs` before everything that waits.
    fn first(&mut self, inputs: Vec<Input>) {
        for input in inputs.into_iter().rev() {
            self.queue.push_front(input);
        }
    }

    /// Does what `effect` asks, and what the answer to it asks next.
    fn answer(&mut self, effect: Effect) -> Option<Effect> {
        match effect {
            Effect::Tree(want) => Some(self.vim.tree_found(want.epoch, None)),
            Effect::Search(want) => Some(self.found(&want)),
            Effect::Clipboard(continuation) => Some(self.vim.reply(&Reply {
                continuation,
                kind: reply::PASTED,
                text: String::from("p\n\nq"),
                error: 0,
            })),
            Effect::Command(command) => Some(self.ex(&command.line)),
            other => {
                self.take(other);
                None
            }
        }
    }

    fn take(&mut self, effect: Effect) {
        match effect {
            Effect::Undo => self.walked(self.at.saturating_sub(1)),
            Effect::Redo => {
                self.walked((self.at + 1).min(self.steps.len() - 1));
            }
            Effect::Fed(fed) => self.fed(&fed),
            Effect::Edits(edits) => edits.iter().for_each(|e| self.edit(e)),
            _ => {}
        }
    }

    fn fed(&mut self, fed: &Fed) {
        let from = if fed.repeat { origin::REPEAT } else { origin::FED };
        self.first(fed.keys.iter().map(|&k| coded(k, from)).collect());
    }

    fn edit(&mut self, edit: &Edit) {
        let at = usize::try_from(edit.at).unwrap();
        let end = at + usize::try_from(edit.len).unwrap();
        self.text.replace_range(at..end, &edit.text);
        if !edit.join {
            self.steps.truncate(self.at + 1);
            self.steps.push(String::new());
            self.at += 1;
        }
        self.steps[self.at].clone_from(&self.text);
    }

    /// `:d` and `:s`, as their commands run them.
    fn ex(&mut self, line: &str) -> Effect {
        let (range, name, _, rest) = ex_parts(line);
        let Ok(lines) = self.vim.lines_of(range) else {
            return Effect::Nothing;
        };
        match name {
            "d" => self.vim.ran(|vim| vim.delete(lines, "")),
            "s" => self.vim.ran(|vim| vim.substitute(lines, rest)),
            _ => Effect::Nothing,
        }
    }

    fn found(&mut self, want: &Want) -> Effect {
        let found: Vec<_> = self
            .text
            .match_indices(want.pattern.as_str())
            .filter(|(_, m)| !m.is_empty())
            .map(|(at, m)| Match {
                over: NONE,
                at: at as u64,
                len: m.len() as u64,
            })
            .collect();
        self.vim.matched(want.epoch, &found, Filled::Whole)
    }

    fn walked(&mut self, to: usize) {
        self.at = to;
        self.text.clone_from(&self.steps[self.at]);
        self.vim.loaded(self.text.as_bytes());
    }

    /// What a host reads after every key.
    fn shown(&mut self) {
        assert_eq!(self.vim.text(), self.text, "the edits make the text");
        let view = self.vim.view(3);
        for at in view.spans.iter().flat_map(|s| [s.from, s.to]) {
            assert!(at <= self.text.len() as u64 + 1, "a span past the text");
        }
        let cursor = usize::try_from(view.cursor).unwrap();
        assert!(self.text.is_char_boundary(cursor), "a cursor in a char");
        let _ = self.vim.status();
    }
}

const fn coded(key: u64, origin: u64) -> Input {
    let press = Press { key, when: 1, source: NONE };
    Input { press, origin, released: false }
}

/// Types `words` over `text`.
fn play(text: &str, words: &[&str]) {
    let mut host = Host::new(text);
    for word in words {
        // Other words find the folds as the edits left them, which is
        // what a macro's keys find.
        while word.starts_with('z')
            && host.vim.advance_folds(Rd(1)).unwrap().pending
        {}
        for key in keys(word).unwrap() {
            host.typed(key);
        }
    }
}

#[test]
fn no_key_ends_the_engine() {
    for seed in 0..1_000 {
        let mut random = Random::new(seed);
        let (text, words) = (random.text(), random.keys(40));
        let ran = std::panic::catch_unwind(|| play(&text, &words));
        assert!(ran.is_ok(), "seed {seed}: {text:?} {}", words.join(" "));
    }
}
