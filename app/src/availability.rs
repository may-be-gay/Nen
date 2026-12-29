fn span(first: u32, last: u32) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}–{last}")
    }
}

pub(super) fn ranges(mut eps: Vec<u32>) -> String {
    range_preview(&mut eps, usize::MAX).0
}

// Stop at a whole range, and count the episodes that are still hidden.
pub(super) fn range_preview(eps: &mut Vec<u32>, max_ranges: usize) -> (String, usize) {
    eps.sort_unstable();
    eps.dedup();
    let mut remaining = eps.len();
    let text = eps
        .chunk_by(|a, b| a.checked_add(1) == Some(*b))
        .take(max_ranges)
        .map(|r| {
            remaining -= r.len();
            span(r[0], r[r.len() - 1])
        })
        .collect::<Vec<_>>()
        .join(", ");
    (text, remaining)
}
