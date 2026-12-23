use super::{draft, laid_over};

#[test]
fn an_edit_is_laid_over_the_chunks_it_is_in() {
    let edits = [draft::SourceEdit { at: 3, bytes: b"abc".to_vec() }];
    let mut chunks = [*b"....", *b"....", *b"...."];
    for (chunk, at) in chunks.iter_mut().zip([0, 4, 8]) {
        laid_over(chunk, at, &edits);
    }
    assert_eq!(chunks, [*b"...a", *b"bc..", *b"...."]);
}
