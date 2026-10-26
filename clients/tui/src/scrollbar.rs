//! Window chrome derived from logical-source-row metrics.

use crate::{Frame, as64, composition, theme};
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::{display, windows::pointer_rows::Metrics};
use reovim_sdk::{look, sgr};

pub fn paint(
    frame: &mut Frame,
    cols: u16,
    rows: u16,
    metrics: Option<Metrics>,
    theme: &sgr::Theme,
) {
    let Some(metrics) = metrics else { return };
    let Some((start, length)) = thumb(&metrics, u64::from(rows)) else {
        return;
    };
    if cols <= 1 {
        return;
    }
    frame.lines.resize(usize::from(rows), String::new());
    frame.runs.resize(usize::from(rows), Vec::new());
    let base = theme::normal(theme);
    for row in 0..rows {
        let active = (start..start + length).contains(&u64::from(row));
        let style = if active { look::INVERSE } else { theme.look(sgr::DIM) };
        let mut line = composition::pane_line(
            &frame.lines[usize::from(row)],
            &frame.runs[usize::from(row)],
            cols - 1,
            base,
        );
        let from = as64(line.text.len());
        line.text.push(if active { '┃' } else { '│' });
        line.runs.push(display::Run {
            from,
            to: as64(line.text.len()),
            style: look::over(base, style),
        });
        frame.lines[usize::from(row)] = line.text;
        frame.runs[usize::from(row)] = line.runs;
    }
}

fn thumb(metrics: &Metrics, height: u64) -> Option<(u64, u64)> {
    if height == 0 || metrics.total <= metrics.visible {
        return None;
    }
    let total = u128::from(metrics.total);
    let visible = u128::from(metrics.visible.max(1).min(metrics.total));
    let length = (u128::from(height) * visible).div_ceil(total);
    let length = u64::try_from(length).ok()?.clamp(1, height);
    let remaining = metrics.total - metrics.visible.min(metrics.total);
    let start = u128::from(metrics.top.min(remaining))
        * u128::from(height - length)
        / u128::from(remaining.max(1));
    Some((u64::try_from(start).ok()?, length))
}

#[cfg(test)]
mod tests {
    use super::{Metrics, thumb};
    use reovim_client_api::{NONE, windows::pointer_rows::Stamp};

    #[test]
    fn thumb_tracks_top_middle_and_end_without_overflow() {
        let mut metrics = Metrics {
            stamp: Stamp { over: NONE, head: 0, mapping: 1 },
            top: 0,
            visible: 20,
            total: 100,
        };
        assert_eq!(thumb(&metrics, 20), Some((0, 4)));
        metrics.top = 40;
        assert_eq!(thumb(&metrics, 20), Some((8, 4)));
        metrics.top = 80;
        assert_eq!(thumb(&metrics, 20), Some((16, 4)));
        metrics.total = u64::MAX;
        assert_eq!(thumb(&metrics, 20), Some((0, 1)));
        metrics.visible = u64::MAX;
        assert_eq!(thumb(&metrics, 20), None);
    }
}
