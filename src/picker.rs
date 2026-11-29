//! Fuzzy ranking for the Navigator and the file picker.

/// Greedy case-insensitive subsequence match. Higher is better; `None` means no match.
pub(crate) fn fuzzy_score(query: &str, candidate: &str) -> Option<i64> {
    let cand: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0i64;
    let mut pos = 0usize;
    let mut prev: Option<usize> = None;
    for q in query
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace())
    {
        let found = pos + cand[pos..].iter().position(|&c| c == q)?;
        score += 10;
        if prev.is_some_and(|p| p + 1 == found) {
            score += 15;
        }
        if found == 0 || matches!(cand[found - 1], '/' | ' ' | '-' | '_' | '.') {
            score += 10;
        }
        prev = Some(found);
        pos = found + 1;
    }
    Some(score - (cand.len() / 4) as i64)
}

/// Indices of matching items, best first. An empty query keeps the input order.
pub(crate) fn rank<'a>(query: &str, items: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut scored: Vec<(i64, usize)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(i, s)| fuzzy_score(query, s).map(|score| (score, i)))
        .collect();
    if !query.trim().is_empty() {
        scored.sort_by(|a, b| b.0.cmp(&a.0));
    }
    scored.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_subsequences() {
        assert!(fuzzy_score("pln", "docs/plan.md").is_some());
        assert!(
            fuzzy_score("PLN", "docs/plan.md").is_some(),
            "case-insensitive"
        );
        assert!(fuzzy_score("xyz", "docs/plan.md").is_none());
        assert!(fuzzy_score("plan", "plan.md") > fuzzy_score("plan", "p-l-a-n.md"));
        assert!(
            fuzzy_score("spec", "docs/specs/design.md")
                > fuzzy_score("spec", "docs/inspector-capabilities.md")
        );
    }

    #[test]
    fn ranks_best_first_and_keeps_order_when_empty() {
        assert_eq!(rank("", ["b", "a"]), [0, 1]);
        assert_eq!(rank("a", ["b", "xa", "a"]), [2, 1]);
    }
}
