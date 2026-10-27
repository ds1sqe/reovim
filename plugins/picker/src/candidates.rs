//! Bounded source snapshots and deterministic query ranking.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::chrome::picker::Item;
use reovim_kernel_interface::Error;

const ENTRIES: usize = 16384;
const BYTES: usize = 16 * 1024 * 1024;

pub struct Candidates {
    pub items: Vec<Item>,
    labels: Vec<(String, usize)>,
    ids: BTreeSet<u64>,
    bytes: usize,
    pub hits: Vec<usize>,
}

impl Candidates {
    pub fn new(items: Vec<Item>) -> Result<Self, Error> {
        let mut candidates = Self {
            items: Vec::new(),
            labels: Vec::new(),
            hits: Vec::new(),
            ids: BTreeSet::new(),
            bytes: 4,
        };
        candidates.append(items)?;
        candidates.hits = (0..candidates.items.len()).collect();
        Ok(candidates)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.labels.clear();
        self.hits.clear();
        self.ids.clear();
        self.bytes = 4;
    }

    pub fn append(&mut self, items: Vec<Item>) -> Result<(), Error> {
        let (mut ids, bytes) = validate(&items)?;
        let total = self.bytes + bytes - 4;
        if self.items.len() + items.len() > ENTRIES || total > BYTES {
            return Err(Error::NoSpace);
        }
        if !self.ids.is_disjoint(&ids) {
            return Err(Error::Invalid);
        }
        self.labels.extend(items.iter().map(label));
        self.items.extend(items);
        self.ids.append(&mut ids);
        self.bytes = total;
        Ok(())
    }

    pub fn filter(&mut self, query: &str) {
        if query.is_empty() {
            self.hits = (0..self.items.len()).collect();
            return;
        }
        let query: Vec<char> =
            query.chars().map(|c| c.to_ascii_lowercase()).collect();
        let mut ranked: Vec<_> = self
            .labels
            .iter()
            .enumerate()
            .filter_map(|(index, (text, length))| {
                score(text, &query)
                    .map(|(gaps, start)| ((gaps, start, *length, index), index))
            })
            .collect();
        ranked.sort_unstable_by_key(|(rank, _)| *rank);
        self.hits = ranked.into_iter().map(|(_, index)| index).collect();
    }
}

fn validate(items: &[Item]) -> Result<(BTreeSet<u64>, usize), Error> {
    if items.len() > ENTRIES {
        return Err(Error::NoSpace);
    }
    let mut ids = BTreeSet::new();
    let mut bytes = 4_usize;
    for item in items {
        if item.text.len() > 1024 || item.doc.len() > 4096 {
            return Err(Error::NoSpace);
        }
        if !ids.insert(item.id) {
            return Err(Error::Invalid);
        }
        bytes = bytes
            .checked_add(16 + item.text.len() + item.doc.len())
            .ok_or(Error::NoSpace)?;
        if bytes > BYTES {
            return Err(Error::NoSpace);
        }
    }
    Ok((ids, bytes))
}

fn label(item: &Item) -> (String, usize) {
    let mut text = item.text.clone();
    text.make_ascii_lowercase();
    let count = text.chars().count();
    (text, count)
}

fn score(text: &str, query: &[char]) -> Option<(usize, usize)> {
    let mut wanted = query.iter();
    let mut next = wanted.next()?;
    let mut first = None;
    for (at, c) in text.chars().enumerate() {
        if c != *next {
            continue;
        }
        let start = *first.get_or_insert(at);
        let Some(following) = wanted.next() else {
            return Some((at - start + 1 - query.len(), start));
        };
        next = following;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    fn candidates(labels: &[&str]) -> Candidates {
        let items = labels
            .iter()
            .enumerate()
            .map(|(id, text)| Item {
                id: id as u64,
                text: (*text).to_string(),
                doc: String::new(),
            })
            .collect();
        Candidates::new(items).unwrap()
    }

    #[test]
    fn ranks_gaps_then_start_then_length_then_source_order() {
        let mut source = candidates(&["a-b", "xab", "abz", "ab", "ab"]);
        source.filter("Ab");
        assert_eq!(source.hits, [3, 4, 2, 1, 0]);
        source.filter("");
        assert_eq!(source.hits, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn unicode_is_exact_and_offsets_are_scalar_positions() {
        let mut source = candidates(&["é界x", "É界x", "界x"]);
        source.filter("éx");
        assert_eq!(source.hits, [0]);
        assert_eq!(score("é界x", &['é', 'x']), Some((1, 0)));
        source.filter("missing");
        assert_eq!(source.hits, []);
    }

    #[test]
    fn duplicate_labels_keep_identity_but_duplicate_ids_are_invalid() {
        let source = candidates(&["same", "same"]);
        assert_ne!(source.items[0].id, source.items[1].id);
        let duplicate = vec![source.items[0].clone(), source.items[0].clone()];
        assert!(matches!(Candidates::new(duplicate), Err(Error::Invalid)));
    }

    #[test]
    fn entry_and_aggregate_bounds_refuse_instead_of_trimming() {
        let mut entries = candidates(&["a"]).items;
        entries[0].text = "x".repeat(1025);
        assert!(matches!(Candidates::new(entries), Err(Error::NoSpace)));
        let entries = (0..ENTRIES)
            .map(|id| Item {
                id: id as u64,
                text: "x".repeat(1024),
                doc: String::new(),
            })
            .collect();
        assert!(matches!(Candidates::new(entries), Err(Error::NoSpace)));
    }
}
