//! Minimal paths preserve line identities under bounded incremental work.

use crate::{
    align::{Align, Edit},
    lines::Lines,
    memory::Held,
};
use alloc::{rc::Rc, vec, vec::Vec};

fn lines(bytes: &[u8]) -> Lines {
    let mut held = Held::new(Rc::default()).unwrap();
    let mut lines = Lines::new();
    while !lines.step(bytes, &mut 3, &mut held).unwrap() {}
    lines
}

fn edits(a: &[u8], b: &[u8]) -> Vec<Edit> {
    let old = lines(a);
    let new = lines(b);
    let mut held = Held::new(Rc::default()).unwrap();
    let mut align = Align::new();
    for _ in 0..100_000 {
        if align.step((a, &old), (b, &new), &mut 3, &mut held).unwrap() {
            align.edits.reverse();
            return align.edits;
        }
    }
    panic!("bounded edit path did not finish");
}

#[test]
fn empty_insertion_deletion_and_unterminated_lines() {
    assert_eq!(edits(b"", b""), []);
    assert_eq!(edits(b"", b"one\n"), [Edit::Insert]);
    assert_eq!(edits(b"one\n", b""), [Edit::Delete]);
    assert_eq!(edits(b"one\n", b"one"), [Edit::Delete, Edit::Insert]);
    assert_eq!(
        edits(b"top\nkeep\n", b"keep\nnew\n"),
        [Edit::Delete, Edit::Equal, Edit::Insert]
    );
}

fn sequences() -> Vec<Vec<u8>> {
    let mut all = vec![Vec::new()];
    for length in 1..=4 {
        for bits in 0..(1 << length) {
            let bytes = sequence(bits, length);
            all.push(bytes);
        }
    }
    all
}

fn sequence(bits: usize, length: usize) -> Vec<u8> {
    (0..length)
        .flat_map(|i| [if bits & (1 << i) == 0 { b'a' } else { b'b' }, b'\n'])
        .collect()
}

fn distance(equal: bool, diagonal: usize, neighbor: usize) -> usize {
    if equal { diagonal } else { neighbor + 1 }
}

fn minimal(a: &[u8], b: &[u8]) -> usize {
    let a: Vec<_> = a.split_inclusive(|b| *b == b'\n').collect();
    let b: Vec<_> = b.split_inclusive(|b| *b == b'\n').collect();
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, a) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b) in b.iter().enumerate() {
            let next = distance(a == b, diagonal, row[j].min(row[j + 1]));
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[test]
fn all_short_repeated_line_paths_are_minimal_and_reconstruct_exactly() {
    for a in sequences() {
        for b in sequences() {
            verify(&a, &b);
        }
    }
}

fn verify(a: &[u8], b: &[u8]) {
    let old: Vec<_> = a.split_inclusive(|b| *b == b'\n').collect();
    let new: Vec<_> = b.split_inclusive(|b| *b == b'\n').collect();
    let path = edits(a, b);
    let mut output = Vec::new();
    let (mut x, mut y, mut distance) = (0, 0, 0);
    for edit in path {
        match edit {
            Edit::Equal => {
                assert_eq!(old[x], new[y]);
                output.extend_from_slice(old[x]);
                x += 1;
                y += 1;
            }
            Edit::Delete => {
                x += 1;
                distance += 1;
            }
            Edit::Insert => {
                output.extend_from_slice(new[y]);
                y += 1;
                distance += 1;
            }
        }
    }
    assert_eq!(output, b);
    assert_eq!(x, old.len());
    assert_eq!(y, new.len());
    assert_eq!(distance, minimal(a, b));
}

#[test]
fn matching_hashes_still_compare_actual_payload() {
    let a = b"first\n";
    let b = b"other\n";
    let old = lines(a);
    let mut new = lines(b);
    new.items[0].hash = old.items[0].hash;
    let mut held = Held::new(Rc::default()).unwrap();
    let mut align = Align::new();
    while !align.step((a, &old), (b, &new), &mut 2, &mut held).unwrap() {}
    align.edits.reverse();
    assert_eq!(align.edits, [Edit::Delete, Edit::Insert]);
    assert_eq!(old.at(0, a.len()), 0);
    assert_eq!(old.at(1, a.len()), a.len());
}

#[test]
fn excessive_edit_distance_refuses_instead_of_returning_an_approximation() {
    let a = b"old\n".repeat(2000);
    let b = b"new\n".repeat(2000);
    let old = lines(&a);
    let new = lines(&b);
    let mut held = Held::new(Rc::default()).unwrap();
    let mut align = Align::new();
    loop {
        match align.step((&a, &old), (&b, &new), &mut 16384, &mut held) {
            Ok(false) => {}
            Ok(true) => panic!("oversized exact trace was admitted"),
            Err(error) => {
                assert_eq!(error, reovim_kernel_interface::Error::NoSpace);
                assert_eq!(align.edits, []);
                break;
            }
        }
    }
}
