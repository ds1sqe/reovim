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

pub fn thumb(metrics: &Metrics, height: u64) -> Option<(u64, u64)> {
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

pub fn seek(metrics: &Metrics, height: u64, row: i64) -> u64 {
    let Some((_, length)) = thumb(metrics, height) else { return 0 };
    let travel = height - length;
    let point =
        (i128::from(row) - i128::from(length / 2)).clamp(0, i128::from(travel));
    let point = u128::try_from(point).unwrap_or(0);
    let range = metrics.total.saturating_sub(metrics.visible);
    u64::try_from(point * u128::from(range) / u128::from(travel.max(1)))
        .unwrap_or(range)
}

pub fn drag(metrics: &Metrics, height: u64, top: u64, delta: i128) -> u64 {
    let Some((_, length)) = thumb(metrics, height) else { return 0 };
    let range = metrics.total.saturating_sub(metrics.visible);
    let amount = delta.unsigned_abs().saturating_mul(u128::from(range))
        / u128::from((height - length).max(1));
    let amount = u64::try_from(amount).unwrap_or(u64::MAX);
    if delta < 0 {
        top.saturating_sub(amount)
    } else {
        top.saturating_add(amount).min(range)
    }
}

#[cfg(test)]
mod tests {
    use super::{Metrics, drag, seek, thumb};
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
        assert_eq!(seek(&metrics, 20, 10), 40);
        assert_eq!(drag(&metrics, 20, 40, -1), 35);
        assert_eq!(drag(&metrics, 20, 40, 1), 45);
        assert_eq!(drag(&metrics, 20, 40, i128::MAX), 80);
        assert_eq!(drag(&metrics, 20, 40, i128::MIN), 0);
        metrics.total = u64::MAX;
        assert_eq!(thumb(&metrics, 20), Some((0, 1)));
        metrics.visible = u64::MAX;
        assert_eq!(thumb(&metrics, 20), None);
    }
}
