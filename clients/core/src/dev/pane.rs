//! One retained window binding and its input arrival boundary.

use super::{
    BTreeMap, FIRST, Handle, NONE, Region, Stream, Vec, VecDeque, open,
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
    Overlay,
    Layout,
    Keyboard,
}

#[derive(Clone, Copy)]
pub(super) struct InputStart {
    pub(super) local: u64,
    pub(super) global: u64,
}

pub(super) struct Pane {
    pub(super) size: window::Size,
    pub(super) overlay: Option<alloc::string::String>,
    pub(super) ask: open::Ask,
    pub(super) asked: Option<open::Ask>,
    pub(super) back: bool,
    pub(super) handoff: Option<InputStart>,
    pub(super) opening: Option<u64>,
    pub(super) keyboard_at: Option<u64>,
    pub(super) before: Option<open::Ask>,
    pub(super) region: Option<Region>,
    pub(super) parked: BTreeMap<alloc::string::String, Region>,
    pub(super) keys: Stream,
    pub(super) current: Vec<u8>,
    pub(super) context: regions::Context,
    pub(super) layout: Option<Handle>,
}

impl Pane {
    pub(super) const fn new(ask: open::Ask) -> Self {
        Self {
            size: FIRST,
            overlay: None,
            ask,
            asked: None,
            back: false,
            handoff: None,
            opening: None,
            keyboard_at: None,
            before: None,
            region: None,
            parked: BTreeMap::new(),
            keys: Stream { held: VecDeque::new(), first: 0 },
            current: Vec::new(),
            context: regions::Context {
                mode: NONE,
                pending: NONE,
                recording: NONE,
                search: NONE,
                keymap: NONE,
                options: NONE,
            },
            layout: None,
        }
    }
}
