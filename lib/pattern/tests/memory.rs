//! What a search asks the allocator for.

use reovim_host::mem::heap;
use reovim_pattern::Pattern;

fn parse(source: &str) -> Pattern {
    Pattern::parse(source, false, false).unwrap()
}

/// The count is the whole process's, so this file holds one test, and
/// the least of a few runs is taken: the harness may allocate beside
/// one of them.
fn allocated(run: impl Fn()) -> u64 {
    let counted = |_| {
        let before = heap().allocs;
        run();
        heap().allocs - before
    };
    (0..16).map(counted).min().unwrap()
}

#[test]
fn a_search_allocates_for_its_answer_and_not_for_the_places_it_tries() {
    let text = "ax \u{e9}\n".repeat(1000);
    let sources = [
        "xy",
        "xq\\|zy",
        "[x]y",
        ".y",
        "\\cXY",
        "a*xy",
        "\\w\\+y",
        "^x",
        "\\(a\\)y",
        "\\(a\\|x\\)*y",
    ];
    for source in sources {
        let pattern = parse(source);
        let missed = || assert_eq!(pattern.find(&text, 0), Ok(None));
        assert!(allocated(missed) <= 1, "{source} at 6000 places");
        let found = text.clone() + "xy axy ay zy";
        let hit = || assert!(pattern.find(&found, 5).unwrap().is_some());
        assert!(allocated(hit) <= 1, "{source} with a match at the end");
    }
    let absent = parse("z");
    let missed = || assert_eq!(absent.find(&text, 0), Ok(None));
    assert_eq!(allocated(missed), 0, "nothing begins as the pattern does");
}
