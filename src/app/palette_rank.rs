//! Ranking for the command palette. Port of `searchPaletteItems` in
//! `src/lib/workspaceState.ts`.

/// How well `label` matches what was typed; `None` hides the entry.
fn score(label: &str, detail: &str, typed: &str) -> Option<i64> {
    if typed.is_empty() {
        return Some(1);
    }
    let label = label.to_lowercase();
    let length = |text: &str| text.chars().count() as i64;
    if label == typed {
        return Some(1000);
    }
    if label.starts_with(typed) {
        return Some(800 - length(&label));
    }
    let acronym: String = label
        .split(|c: char| c.is_whitespace() || "_-/.".contains(c))
        .filter_map(|word| word.chars().next())
        .collect();
    if acronym.starts_with(typed) {
        return Some(600 - length(typed));
    }
    if let Some(at) = label.find(typed) {
        return Some(400 - at as i64);
    }
    detail.to_lowercase().contains(typed).then_some(50)
}

/// Indexes of the matching `(label, detail)` entries, best first and at most `limit`.
pub fn search(entries: &[(String, String)], typed: &str, limit: usize) -> Vec<usize> {
    let typed = typed.trim().to_lowercase();
    let mut found: Vec<(i64, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, (label, detail))| Some((score(label, detail, &typed)?, index)))
        .collect();
    found.sort_by_key(|(score, index)| (-score, *index));
    found
        .into_iter()
        .take(limit)
        .map(|(_, index)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::search;

    fn entries() -> Vec<(String, String)> {
        [
            ("New query", "workspace"),
            ("public.new_orders", "table"),
            ("Server monitor", "tools"),
            ("sm", "table"),
        ]
        .map(|(label, detail)| (label.to_string(), detail.to_string()))
        .to_vec()
    }

    #[test]
    fn ranks_exact_then_acronym_then_substring_then_detail() {
        assert_eq!(search(&entries(), "sm", 10), [3, 2]);
        assert_eq!(search(&entries(), "NEW", 10), [0, 1]);
        assert_eq!(search(&entries(), "tools", 10), [2]);
        assert_eq!(search(&entries(), "", 2), [0, 1]);
        assert!(search(&entries(), "zzz", 10).is_empty());
    }
}
