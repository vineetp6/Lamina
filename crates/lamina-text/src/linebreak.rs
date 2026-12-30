//! Line breaking: UAX #14 opportunities, hyphenation points, greedy breaking and Knuth-Plass
//! optimal breaking (Req 36.6).
//!
//! The breakers work on a [`Measure`]: cumulative widths per byte offset plus the candidate
//! break positions, so they are independent of shaping.

use crate::hyphen;

const EPS: f64 = 1e-6;

/// A place where a line may end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreakNode {
    /// Offset where the next line starts.
    pub pos: usize,
    /// Offset where this line's visible content ends (before trailing spaces).
    pub trim: usize,
    /// A hyphen is drawn at the end of the line.
    pub hyphen: bool,
}

/// Widths of a paragraph.
pub struct Measure<'a> {
    pub len: usize,
    /// `cum[b]` is the total advance of clusters that start before byte `b`. Length `len + 1`.
    pub cum: &'a [f64],
    /// `spaces[b]` is the number of stretchable spaces before byte `b`. Length `len + 1`.
    pub spaces: &'a [u32],
    /// Candidates in increasing order, all in `1..len`.
    pub nodes: Vec<BreakNode>,
    /// Sorted offsets where a glyph cluster starts (used for emergency breaks in greedy mode).
    pub clusters: &'a [usize],
    pub space_w: f64,
    pub hyphen_w: f64,
}

/// A chosen line end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineEnd {
    pub pos: usize,
    pub hyphen: bool,
}

/// UAX #14 break opportunities of `text` plus (optionally) hyphenation points, as
/// `(offset, hyphen)`. Mandatory breaks at the very end are not included.
pub fn candidates(text: &str, hyphenate: bool, lang: Option<&str>) -> Vec<(usize, bool)> {
    let mut out: Vec<(usize, bool)> = unicode_linebreak::linebreaks(text)
        .filter(|(i, _)| *i < text.len())
        .map(|(i, _)| (i, false))
        .collect();
    if hyphenate {
        for p in hyphen::break_points(text, lang) {
            out.push((p, true));
        }
        out.sort_by_key(|c| c.0);
        out.dedup_by_key(|c| c.0);
    }
    out
}

/// Offset of the end of `text[..end]` with trailing spaces removed.
pub fn trim_end(text: &str, end: usize) -> usize {
    text[..end].trim_end_matches(|c: char| c.is_whitespace() && c != '\u{a0}').len()
}

impl Measure<'_> {
    fn width(&self, start: usize, n: &BreakNode) -> f64 {
        let t = n.trim.max(start);
        self.cum[t] - self.cum[start] + if n.hyphen { self.hyphen_w } else { 0.0 }
    }

    fn space_count(&self, start: usize, n: &BreakNode) -> f64 {
        let t = n.trim.max(start);
        f64::from(self.spaces[t] - self.spaces[start])
    }

    fn end_node(&self) -> BreakNode {
        BreakNode { pos: self.len, trim: self.len, hyphen: false }
    }
}

/// Greedy first-fit breaking. `line_width(i)` is the available width of line `i`.
/// Words wider than a line are split at cluster boundaries.
pub fn greedy(m: &Measure<'_>, text: &str, line_width: &dyn Fn(usize) -> f64) -> Vec<LineEnd> {
    let mut ends = Vec::new();
    let mut start = 0usize;
    let mut line = 0usize;
    let mut end = m.end_node();
    end.trim = trim_end(text, m.len);
    while start < m.len {
        let limit = line_width(line);
        if m.width(start, &end) <= limit + EPS {
            break;
        }
        let mut best: Option<&BreakNode> = None;
        for n in m.nodes.iter().filter(|n| n.pos > start) {
            if m.width(start, n) <= limit + EPS {
                best = Some(n);
            } else {
                break;
            }
        }
        let next = match best {
            Some(n) => LineEnd { pos: n.pos, hyphen: n.hyphen },
            None => {
                // Nothing fits: split the first word at a cluster boundary.
                let word_end = m.nodes.iter().find(|n| n.pos > start).map_or(m.len, |n| n.pos);
                let fit = m.clusters.iter().copied().filter(|&c| c > start && c < word_end && m.cum[c] - m.cum[start] <= limit + EPS).max();
                match fit {
                    Some(c) => LineEnd { pos: c, hyphen: false },
                    None => LineEnd { pos: word_end, hyphen: m.nodes.iter().any(|n| n.pos == word_end && n.hyphen) },
                }
            }
        };
        if next.pos >= m.len {
            break;
        }
        ends.push(next);
        start = next.pos;
        line += 1;
    }
    ends
}

/// Knuth-Plass optimal breaking over the candidate nodes. Total demerits combine badness of
/// each line's spaces, a penalty per hyphen and a larger one for consecutive hyphens.
pub fn knuth_plass(m: &Measure<'_>, text: &str, line_width: &dyn Fn(usize) -> f64) -> Vec<LineEnd> {
    let mut nodes = Vec::with_capacity(m.nodes.len() + 2);
    nodes.push(BreakNode { pos: 0, trim: 0, hyphen: false });
    nodes.extend(m.nodes.iter().copied());
    let mut end = m.end_node();
    end.trim = trim_end(text, m.len);
    nodes.push(end);
    let n = nodes.len();
    let last = n - 1;

    let mut best = vec![f64::INFINITY; n];
    let mut prev = vec![0usize; n];
    let mut lines = vec![0usize; n];
    best[0] = 0.0;
    for j in 1..n {
        for i in (0..j).rev() {
            if !best[i].is_finite() {
                continue;
            }
            let limit = line_width(lines[i]);
            let w = m.width(nodes[i].pos, &nodes[j]);
            let sp = m.space_count(nodes[i].pos, &nodes[j]) * m.space_w;
            let badness = if j == last && w <= limit + EPS {
                0.0
            } else if w < limit {
                let stretch = sp * 0.5;
                if stretch < EPS {
                    10_000.0
                } else {
                    (100.0 * ((limit - w) / stretch).powi(3)).min(10_000.0)
                }
            } else {
                let shrink = sp * 0.33;
                let over = w - limit;
                if over <= EPS {
                    0.0
                } else if shrink > EPS && over <= shrink {
                    100.0 * (over / shrink).powi(3)
                } else if i + 1 == j {
                    1e9
                } else {
                    break;
                }
            };
            let pen = if nodes[j].hyphen { 50.0 } else { 0.0 };
            let mut dem = (10.0 + badness).powi(2) + pen * pen;
            if nodes[i].hyphen && nodes[j].hyphen {
                dem += 3000.0;
            }
            let total = best[i] + dem;
            if total < best[j] {
                best[j] = total;
                prev[j] = i;
                lines[j] = lines[i] + 1;
            }
        }
    }
    let mut ends = Vec::new();
    let mut j = prev[last];
    while j != 0 {
        ends.push(LineEnd { pos: nodes[j].pos, hyphen: nodes[j].hyphen });
        j = prev[j];
    }
    ends.reverse();
    ends
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure<'a>(text: &str, cum: &'a mut Vec<f64>, sp: &'a mut Vec<u32>, clusters: &'a mut Vec<usize>) -> Measure<'a> {
        // Every ASCII letter is 10 wide, a space is 4 wide.
        let mut c = 0.0;
        let mut s = 0;
        cum.clear();
        sp.clear();
        for (i, ch) in text.char_indices() {
            cum.push(c);
            sp.push(s);
            clusters.push(i);
            if ch == ' ' {
                c += 4.0;
                s += 1;
            } else {
                c += 10.0;
            }
        }
        cum.push(c);
        sp.push(s);
        let nodes = candidates(text, false, None)
            .into_iter()
            .map(|(pos, hyphen)| BreakNode { pos, trim: trim_end(text, pos), hyphen })
            .collect();
        Measure { len: text.len(), cum, spaces: sp, nodes, clusters, space_w: 4.0, hyphen_w: 5.0 }
    }

    #[test]
    fn greedy_fills_lines_and_splits_long_words() {
        let t = "aaa bbb ccc";
        let (mut a, mut b, mut c) = (vec![], vec![], vec![]);
        let m = measure(t, &mut a, &mut b, &mut c);
        let ends = greedy(&m, t, &|_| 70.0);
        assert_eq!(ends, vec![LineEnd { pos: 8, hyphen: false }]);
        let t = "abcdefghij";
        let (mut a, mut b, mut c) = (vec![], vec![], vec![]);
        let m = measure(t, &mut a, &mut b, &mut c);
        let ends = greedy(&m, t, &|_| 40.0);
        assert_eq!(ends.iter().map(|e| e.pos).collect::<Vec<_>>(), vec![4, 8]);
    }

    #[test]
    fn knuth_plass_beats_greedy_on_total_badness() {
        // Greedy packs "aa bb" then a loose line; Knuth-Plass evens the lines out.
        let t = "aaa bb cc ddddddd";
        let (mut a, mut b, mut c) = (vec![], vec![], vec![]);
        let m = measure(t, &mut a, &mut b, &mut c);
        let g = greedy(&m, t, &|_| 80.0);
        let k = knuth_plass(&m, t, &|_| 80.0);
        assert!(!k.is_empty());
        let slack = |ends: &[LineEnd]| {
            let mut start = 0;
            let mut total = 0.0;
            let mut all: Vec<usize> = ends.iter().map(|e| e.pos).collect();
            all.push(t.len());
            for (i, p) in all.iter().enumerate() {
                if i + 1 < all.len() {
                    let w = m.cum[trim_end(t, *p)] - m.cum[start];
                    total += (80.0 - w).powi(2);
                }
                start = *p;
            }
            total
        };
        assert!(slack(&k) <= slack(&g) + 1e-9);
    }
}
