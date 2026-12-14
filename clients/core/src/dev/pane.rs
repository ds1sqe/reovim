//! One retained window binding and its input arrival boundary.

use super::{
    BTreeMap, FIRST, Handle, NONE, Rd, Region, Stream, Vec, VecDeque, open,
    regions, window,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Part {
    Window,
    Dir,
    Ask,
    Size,
    View,
    Current,
    Context,
    Kind,
    Overlay,
    Layout,
    Keyboard,
    Decoration,
}

#[derive(Clone, Copy)]
pub(super) struct InputStart {
    pub(super) local: u64,
    pub(super) global: u64,
}

pub(super) struct Pane {
    pub(super) tab: Rd,
    pub(super) place: Option<reovim_client_api::windows::windows::Place>,
    pub(super) bar: Option<Rd>,
    pub(super) decoration: reovim_client_api::windows::window_looks::Decoration,
    pub(super) size: window::Size,
    pub(super) overlay: Option<alloc::string::String>,
    pub(super) ask: open::Ask,
    pub(super) asked: Option<open::Ask>,
    pub(super) back: bool,
    pub(super) handoff: Option<InputStart>,
    pub(super) before: Option<open::Ask>,
    pub(super) region: Option<Region>,
    pub(super) parked: BTreeMap<alloc::string::String, Region>,
    pub(super) keys: Stream,
    pub(super) current: Vec<u8>,
    pub(super) kind: Option<(Rd, Rd)>,
    pub(super) context: regions::Context,
    pub(super) layout: Option<Handle>,
}

impl Pane {
    pub(super) const fn new(ask: open::Ask) -> Self {
        Self {
            tab: NONE,
            place: None,
            bar: None,
            decoration: reovim_client_api::windows::window_looks::Decoration {
                border: Vec::new(),
                title: alloc::string::String::new(),
                look: 0,
            },
            size: FIRST,
            overlay: None,
            ask,
            asked: None,
            back: false,
            handoff: None,
            before: None,
            region: None,
            parked: BTreeMap::new(),
            keys: Stream { held: VecDeque::new(), first: 0 },
            current: Vec::new(),
            kind: None,
            context: regions::Context {
                mode: NONE,
                pending: NONE,
                recording: NONE,
                search: NONE,
                keymap: NONE,
                options: NONE,
                folds: NONE,
            },
            layout: None,
        }
    }
}
