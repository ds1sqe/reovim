//! Temporary width is applied only to a fresh copy of the logical tree.
use super::{Allocation, Calls, Error, Geometry, NONE, Rd, Vec, geometry};

impl Geometry {
    pub(crate) fn enlarge(&self, target: Option<(Rd, u64)>) -> bool {
        if self.enlargement.replace(target) == target {
            return false;
        }
        self.cached.borrow_mut().take();
        true
    }

    pub(crate) fn can_widen(&self, window: Rd) -> bool {
        let cached = self.cached.borrow();
        let Some(a) = cached.as_ref() else {
            return false;
        };
        a.key.zoom == NONE
            && a.rectangles.iter().any(|r| {
                r.window == window && (a.enlarged || r.cols < a.key.size.cols)
            })
    }

    pub(crate) const fn zoom_requested(&self) -> bool {
        self.enlargement.get().is_some()
    }

    pub(crate) fn enlarged(&self) -> bool {
        self.cached.borrow().as_ref().is_some_and(|a| a.enlarged)
    }
}

pub(super) fn plan(
    provider: &Geometry,
    ctx: &dyn Calls,
    request: &geometry::Tree,
) -> Result<Allocation, Error> {
    let mut tree = provider.tree(ctx, request)?;
    let places = provider.places(ctx, request.revision)?;
    let mut size = places.files(&request.size, provider.screen_rows.get());
    let mut solo = request.zoom;
    let mut enlarged = false;
    let mut hide_side = false;
    if let Some((window, cols)) = provider.enlargement.get()
        && solo == NONE
        && provider.focused(ctx)?.window == window
        && let Ok(leaf) = tree.leaf(window)
    {
        let current = tree.allocate(&size)?.areas[&leaf].cols;
        enlarged = current < cols.min(request.size.cols);
        hide_side = enlarged && cols > size.cols;
        if hide_side {
            size.cols = request.size.cols;
        }
        if enlarged && (hide_side || !tree.widen(&size, window, cols)?) {
            solo = window;
        }
    }
    let (mut rectangles, mut edges) = if solo == NONE {
        (tree.allocate(&size)?.windows, tree.edges(&size, request.revision)?)
    } else {
        tree.leaf(solo)?;
        (
            alloc::vec![geometry::Rect {
                window: solo,
                row: 0,
                col: 0,
                rows: size.rows,
                cols: size.cols,
            }],
            Vec::new(),
        )
    };
    if !hide_side {
        for area in
            rectangles.iter_mut().chain(edges.iter_mut().map(|e| &mut e.rect))
        {
            area.col += places.offset(&request.size);
        }
    }
    Ok(Allocation {
        key: request.clone(),
        rectangles,
        edges,
        enlarged,
        hide_side,
    })
}
