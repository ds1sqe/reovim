//! Random keys on short texts: no key may end the engine, and the
//! edits it hands over must rebuild the text it shows.

mod common;

use common::{Vim, host::Host};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::notation::keys;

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
    "zO zC [z ]z d]z d[z <BS> <BS> 3<BS> d<BS> c<BS> gp gP vI VA v3l2gP",
    "zf zo zc za zd zR zM zj zk zE zfj zfip zv zx zcj zcdj zMj zMk \
     zMkié<Down> zMkié<Down> zMkié<Down>",
    "<C-v>A<CR><Esc> <C-v>jA<CR> <C-v>I<CR><Esc> <C-v>c<CR><Esc> \
     <C-v>A<CR>x<Esc> R<CR><BS><Esc> i<Esc> i<Esc> a<Esc> . .",
    ": : ' ' , ; $ % . / ? \\ + - = <CR> <CR> <CR> :d<CR> :2,3d<CR> :$<CR> \
     :0<CR>",
    ":%s/b/\\r/g<CR> :s/$/é/<CR> :'<lt>,'>d<CR> :'<lt>,'>s/^/x/<CR> \
     :/b/d<CR> :&<CR> :g/a/s//b/<CR> :g/b/d<CR>",
    "qa qa q @a @a @@ @: 3@a u",
    "9999999999 99999999999999999999 9999999999p v99999999999999999999p \
     9999999999. 9999999999ix<CR><Esc> 9999999999RX<Esc> 9999999999>> \
     99999999999999999999| 9999999999dw V99999999999999999999>",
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

/// Types `words` over `text`.
fn play(text: &str, words: &[&str]) {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    if text.len() % 2 == 1 {
        vim.set("foldmethod=indent foldlevel=0");
    }
    while vim.advance_folds(Rd(1)).unwrap().pending {}
    let mut host = Host::with(vim, text);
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
