//! Presentation meanings over the language's structural captures.

use alloc::vec::Vec;
use core::ops::Range;

use reovim_client_api::looks::Look;
use reovim_kernel_interface::Error;
use reovim_sdk::sgr;
use reovim_syntax_api::view::Decoration;

pub fn looks(
    text: &str,
    visible: Range<usize>,
    captures: &[Decoration],
    conceal: bool,
) -> Result<Vec<Look>, Error> {
    let mut markers = Vec::new();
    for capture in captures {
        let range = interval(text, capture)?;
        match capture.kind.as_str() {
            "marker" => markers.push(range),
            "link" => link_markers(text, captures, range, &mut markers)?,
            _ => (),
        }
    }
    markers.sort_by_key(|range| (range.start, range.end));
    let markers = merged(markers);
    let mut found = Vec::new();
    for capture in captures {
        let Some(style) = meaning(&capture.kind) else { continue };
        let range = interval(text, capture)?;
        let range = range.start.max(visible.start)..range.end.min(visible.end);
        styled(text, range, style, &markers, &mut found)?;
    }
    if conceal {
        for marker in markers {
            let range =
                marker.start.max(visible.start)..marker.end.min(visible.end);
            styled(text, range, sgr::MARKER, &[], &mut found)?;
        }
    }
    found.sort_by_key(|look| (look.from, look.priority));
    Ok(found)
}

fn interval(text: &str, capture: &Decoration) -> Result<Range<usize>, Error> {
    let from = usize::try_from(capture.at).map_err(|_| Error::Invalid)?;
    let end = capture.at.checked_add(capture.len).ok_or(Error::Invalid)?;
    let to = usize::try_from(end).map_err(|_| Error::Invalid)?;
    if from > to
        || to > text.len()
        || !text.is_char_boundary(from)
        || !text.is_char_boundary(to)
    {
        return Err(Error::Invalid);
    }
    Ok(from..to)
}

fn link_markers(
    text: &str,
    captures: &[Decoration],
    link: Range<usize>,
    markers: &mut Vec<Range<usize>>,
) -> Result<(), Error> {
    let label = captures.iter().find(|capture| {
        capture.kind == "link.text"
            && capture.at >= link.start as u64
            && capture
                .at
                .checked_add(capture.len)
                .is_some_and(|end| end <= link.end as u64)
    });
    if let Some(label) = label {
        let label = interval(text, label)?;
        markers.extend([link.start..label.start, label.end..link.end]);
    }
    Ok(())
}

fn merged(ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let mut result: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) =
            result.last_mut().filter(|last| range.start <= last.end)
        {
            last.end = last.end.max(range.end);
        } else {
            result.push(range);
        }
    }
    result
}

fn meaning(kind: &str) -> Option<u64> {
    Some(match kind {
        "heading" => sgr::HEADING,
        "strong" => sgr::STRONG,
        "emphasis" => sgr::EMPHASIS,
        "code" => sgr::CODE,
        "link.text" => sgr::LINK,
        "quote" => sgr::QUOTE,
        "rule" => sgr::RULE,
        "fence" => sgr::FENCE,
        _ => return None,
    })
}

fn styled(
    text: &str,
    range: Range<usize>,
    style: u64,
    markers: &[Range<usize>],
    found: &mut Vec<Look>,
) -> Result<(), Error> {
    if range.start >= range.end {
        return Ok(());
    }
    let mut at = range.start;
    for line in text[range].split_inclusive('\n') {
        let end = at + line.trim_end_matches('\n').len();
        pieces(at..end, style, markers, found)?;
        at += line.len();
    }
    Ok(())
}

fn pieces(
    range: Range<usize>,
    style: u64,
    markers: &[Range<usize>],
    found: &mut Vec<Look>,
) -> Result<(), Error> {
    let mut from = range.start;
    let first = markers.partition_point(|marker| marker.end <= from);
    if style != sgr::FENCE && style != sgr::MARKER {
        for marker in markers[first..]
            .iter()
            .take_while(|marker| marker.start < range.end)
        {
            push(found, from..marker.start.min(range.end), style)?;
            from = from.max(marker.end);
        }
    }
    push(found, from..range.end, style)
}

fn push(
    found: &mut Vec<Look>,
    range: Range<usize>,
    style: u64,
) -> Result<(), Error> {
    if range.start >= range.end {
        return Ok(());
    }
    if found.len() == 4096 {
        return Err(Error::NoSpace);
    }
    found.push(Look {
        until: 0,
        from: range.start as u64,
        to: range.end as u64,
        style,
        priority: if style == sgr::MARKER { 20 } else { 10 },
    });
    Ok(())
}
