//! Line diff for "changes since last seen". Trims the common prefix and suffix, then runs an LCS
//! over the middle. A middle too big for the table becomes one replaced block.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineTag {
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hunk {
    /// Row in the new text where the hunk starts; for a pure removal, the row after the gap.
    pub(crate) row: usize,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) lines: Vec<(LineTag, String)>,
}

const MAX_CELLS: usize = 1_000_000;

enum Op<'a> {
    Same,
    Add(&'a str),
    Del(&'a str),
}

pub(crate) fn hunks(old: &str, new: &str) -> Vec<Hunk> {
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    let mut ops = Vec::new();
    if (am.len() + 1) * (bm.len() + 1) <= MAX_CELLS {
        lcs_ops(am, bm, &mut ops);
    } else {
        ops.extend(am.iter().map(|l| Op::Del(l)));
        ops.extend(bm.iter().map(|l| Op::Add(l)));
    }
    group(ops, prefix)
}

fn lcs_ops<'a>(a: &[&'a str], b: &[&'a str], ops: &mut Vec<Op<'a>>) {
    let w = b.len() + 1;
    let mut dp = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            dp[i * w + j] = if a[i] == b[j] {
                dp[(i + 1) * w + j + 1] + 1
            } else {
                dp[(i + 1) * w + j].max(dp[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            ops.push(Op::Same);
            i += 1;
            j += 1;
        } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
            ops.push(Op::Del(a[i]));
            i += 1;
        } else {
            ops.push(Op::Add(b[j]));
            j += 1;
        }
    }
    ops.extend(a[i..].iter().map(|l| Op::Del(l)));
    ops.extend(b[j..].iter().map(|l| Op::Add(l)));
}

fn group(ops: Vec<Op<'_>>, mut row: usize) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    let mut open = false;
    for op in ops {
        let (tag, line) = match op {
            Op::Same => {
                open = false;
                row += 1;
                continue;
            }
            Op::Add(l) => (LineTag::Added, l),
            Op::Del(l) => (LineTag::Removed, l),
        };
        if !open {
            out.push(Hunk {
                row,
                added: 0,
                removed: 0,
                lines: Vec::new(),
            });
            open = true;
        }
        let hunk = out.last_mut().expect("hunk is open");
        match tag {
            LineTag::Added => {
                hunk.added += 1;
                row += 1;
            }
            LineTag::Removed => hunk.removed += 1,
        }
        hunk.lines.push((tag, line.to_owned()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(old: &str, new: &str) -> Vec<(usize, usize, usize)> {
        hunks(old, new)
            .iter()
            .map(|h| (h.row, h.added, h.removed))
            .collect()
    }

    #[test]
    fn finds_replacements_additions_and_removals() {
        assert!(hunks("a\nb\n", "a\nb\n").is_empty());
        let h = hunks("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n");
        assert_eq!(
            h[0].lines,
            [
                (LineTag::Removed, "b".to_string()),
                (LineTag::Added, "B".to_string())
            ]
        );
        assert_eq!(
            summary("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n"),
            [(1, 1, 1), (4, 1, 0)]
        );
        assert_eq!(summary("a\nb\nc", "a\nc"), [(1, 0, 1)]);
    }

    #[test]
    fn falls_back_to_one_block_for_huge_rewrites() {
        let old: String = (0..1500).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..1500).map(|i| format!("b{i}\n")).collect();
        assert_eq!(summary(&old, &new), [(0, 1500, 1500)]);
    }
}
