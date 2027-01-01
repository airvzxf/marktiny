//! Unicode-safe case-insensitive document search and highlight range matching.

use std::ops::Range;

use crate::index::DocumentIndex;

/// Search match record referencing a single block in a [`DocumentIndex`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchHit {
    /// Block index within [`DocumentIndex`].
    pub block_index: usize,
    /// Number of non-overlapping case-insensitive matches inside the block.
    pub match_count: usize,
}

/// Performs a Unicode-safe, case-insensitive search across all blocks in `index`.
#[must_use]
pub fn search_document(index: &DocumentIndex, query: &str) -> Vec<SearchHit> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let needle = trimmed.to_lowercase();
    let needle_is_ascii = needle.is_ascii();
    let mut hits = Vec::new();

    for block_index in 0..index.block_count() {
        let Some(slice) = index.slice_str(block_index) else {
            continue;
        };
        let match_count = if needle_is_ascii && slice.is_ascii() {
            count_ascii_case_insensitive(slice.as_bytes(), needle.as_bytes())
        } else {
            find_unicode_match_ranges(slice, trimmed).len()
        };
        if match_count > 0 {
            hits.push(SearchHit {
                block_index,
                match_count,
            });
        }
    }

    hits
}

/// Finds all non-overlapping, case-insensitive occurrences of `query` in `text`,
/// returning valid UTF-8 byte ranges in the original `text` slice.
///
/// Every returned `Range<usize>` is guaranteed to lie on UTF-8 character boundaries of `text`,
/// including for accented characters (`diseño`, `evaluación`), punctuation (`—`), and
/// characters whose lowercase form changes byte length.
#[must_use]
pub fn find_unicode_match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let trimmed = query.trim();
    if trimmed.is_empty() || text.is_empty() {
        return Vec::new();
    }

    let needle = trimmed.to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }

    if text.is_ascii() && needle.is_ascii() {
        return find_ascii_ranges(text.as_bytes(), needle.as_bytes());
    }

    // Build a lowered copy while tracking the original UTF-8 character byte span for each byte.
    let mut lowered = String::with_capacity(text.len());
    let mut byte_origin: Vec<(usize, usize)> = Vec::with_capacity(text.len());

    for (orig_start, ch) in text.char_indices() {
        let orig_end = orig_start + ch.len_utf8();
        for lower_ch in ch.to_lowercase() {
            let before = lowered.len();
            lowered.push(lower_ch);
            let added = lowered.len() - before;
            for _ in 0..added {
                byte_origin.push((orig_start, orig_end));
            }
        }
    }

    let mut ranges = Vec::new();
    let mut cursor = 0usize;
    while cursor < lowered.len() {
        let Some(tail) = lowered.get(cursor..) else {
            break;
        };
        let Some(rel) = tail.find(&needle) else {
            break;
        };
        let match_start = cursor + rel;
        let match_end = match_start + needle.len();
        if let (Some(&(orig_start, _)), Some(&(_, orig_end))) = (
            byte_origin.get(match_start),
            byte_origin.get(match_end.saturating_sub(1)),
        ) && orig_start < orig_end
            && text.is_char_boundary(orig_start)
            && text.is_char_boundary(orig_end)
        {
            ranges.push(orig_start..orig_end);
        }
        cursor = match_end;
    }

    ranges
}

fn find_ascii_ranges(haystack: &[u8], needle_lower: &[u8]) -> Vec<Range<usize>> {
    if needle_lower.is_empty() || needle_lower.len() > haystack.len() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut i = 0;
    let limit = haystack.len() - needle_lower.len();
    while i <= limit {
        let matched = haystack
            .get(i..i + needle_lower.len())
            .is_some_and(|window| {
                window
                    .iter()
                    .zip(needle_lower.iter())
                    .all(|(&h, &n)| h.to_ascii_lowercase() == n)
            });
        if matched {
            ranges.push(i..i + needle_lower.len());
            i += needle_lower.len();
        } else {
            i += 1;
        }
    }
    ranges
}

fn count_ascii_case_insensitive(haystack: &[u8], needle_lower: &[u8]) -> usize {
    if needle_lower.is_empty() || needle_lower.len() > haystack.len() {
        return 0;
    }
    let mut count = 0;
    let mut i = 0;
    let limit = haystack.len() - needle_lower.len();
    while i <= limit {
        let matched = haystack
            .get(i..i + needle_lower.len())
            .is_some_and(|window| {
                window
                    .iter()
                    .zip(needle_lower.iter())
                    .all(|(&h, &n)| h.to_ascii_lowercase() == n)
            });
        if matched {
            count += 1;
            i += needle_lower.len();
        } else {
            i += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_unicode_spanish_ranges_with_valid_utf8_boundaries() {
        let text = "Diseño arquitectónico — Evaluación de diseño en Wayland.";
        let ranges = find_unicode_match_ranges(text, "DISEÑO");
        assert_eq!(ranges.len(), 2);
        assert_eq!(text.get(ranges[0].clone()), Some("Diseño"));
        assert_eq!(text.get(ranges[1].clone()), Some("diseño"));

        let eval_ranges = find_unicode_match_ranges(text, "evaluación");
        assert_eq!(eval_ranges.len(), 1);
        assert_eq!(text.get(eval_ranges[0].clone()), Some("Evaluación"));

        let dash_ranges = find_unicode_match_ranges(text, "—");
        assert_eq!(dash_ranges.len(), 1);
        assert_eq!(text.get(dash_ranges[0].clone()), Some("—"));
    }

    #[test]
    fn search_document_counts_matches_across_blocks() -> Result<(), Box<dyn std::error::Error>> {
        let src =
            "# Wayland Title\n\nWayland on KDE and wayland again.\n\nEvaluación del diseño.\n";
        let idx = DocumentIndex::from_bytes(src.as_bytes().to_vec())?;
        let hits = search_document(&idx, "wayland");
        assert_eq!(
            hits,
            vec![
                SearchHit {
                    block_index: 0,
                    match_count: 1,
                },
                SearchHit {
                    block_index: 1,
                    match_count: 2,
                },
            ]
        );
        let es_hits = search_document(&idx, "EVALUACIÓN");
        assert_eq!(
            es_hits,
            vec![SearchHit {
                block_index: 2,
                match_count: 1,
            }]
        );
        Ok(())
    }
}
