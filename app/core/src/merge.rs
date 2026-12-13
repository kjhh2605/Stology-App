//! Deterministic line-based three-way merge (diff3) for Markdown notes.
//! Lines keep their terminators, so CRLF and a missing final newline survive.
use std::collections::HashMap;

pub struct Merged {
    pub text: String,
    pub conflicts: usize,
}

/// Edit distance above which the trimmed middle of a diff is one changed chunk.
/// Bounds both time, O((N+M)·D), and backtracking memory, O(D²).
const MAX_EDITS: usize = 2000;

/// Line-based three-way merge. Where both sides changed the same lines differently, `mine` is kept and counted.
pub fn merge3(base: &str, mine: &str, theirs: &str) -> Merged {
    if mine == theirs || theirs == base {
        return Merged { text: mine.to_owned(), conflicts: 0 };
    }
    if mine == base {
        return Merged { text: theirs.to_owned(), conflicts: 0 };
    }
    let b: Vec<&str> = base.split_inclusive('\n').collect();
    let m: Vec<&str> = mine.split_inclusive('\n').collect();
    let t: Vec<&str> = theirs.split_inclusive('\n').collect();
    fn tokens<'a>(ids: &mut HashMap<&'a str, u32>, lines: &[&'a str]) -> Vec<u32> {
        lines
            .iter()
            .map(|line| {
                let next = ids.len() as u32;
                *ids.entry(line).or_insert(next)
            })
            .collect()
    }
    let mut ids = HashMap::new();
    let (bi, mi, ti) = (tokens(&mut ids, &b), tokens(&mut ids, &m), tokens(&mut ids, &t));
    let to_mine = matches(&bi, &mi);
    let to_theirs = matches(&bi, &ti);

    let mut text = String::with_capacity(mine.len().max(theirs.len()));
    let mut conflicts = 0;
    let (mut o, mut a, mut c) = (0, 0, 0);
    loop {
        if o < b.len() && to_mine[o] == Some(a) && to_theirs[o] == Some(c) {
            text.push_str(b[o]);
            o += 1;
            a += 1;
            c += 1;
            continue;
        }
        let (end, a_end, c_end) = (o..b.len())
            .find_map(|k| Some((k, to_mine[k]?, to_theirs[k]?)))
            .unwrap_or((b.len(), m.len(), t.len()));
        let (bb, mm, tt) = (&b[o..end], &m[a..a_end], &t[c..c_end]);
        if bb.is_empty() && mm.is_empty() && tt.is_empty() {
            break;
        }
        let chosen: &[&str] = if mm == bb {
            tt
        } else if tt == bb || mm == tt {
            mm
        } else if bb.len() == mm.len() && mm.len() == tt.len() {
            for ((x, y), z) in bb.iter().zip(mm).zip(tt) {
                text.push_str(if y == x {
                    z
                } else if z == x || y == z {
                    y
                } else {
                    conflicts += 1;
                    y
                });
            }
            &[]
        } else {
            conflicts += 1;
            mm
        };
        for line in chosen {
            text.push_str(line);
        }
        o = end;
        a = a_end;
        c = c_end;
    }
    Merged { text, conflicts }
}

/// For every line of `a`, the index of the line of `b` it is matched with in a
/// shortest edit script (Myers), or `None` when it was deleted or changed.
fn matches(a: &[u32], b: &[u32]) -> Vec<Option<usize>> {
    let mut result = vec![None; a.len()];
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    for (i, slot) in result.iter_mut().enumerate().take(prefix) {
        *slot = Some(i);
    }
    for k in 0..suffix {
        result[a.len() - 1 - k] = Some(b.len() - 1 - k);
    }
    let (x, y) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    if !x.is_empty() && !y.is_empty() {
        for (i, j) in myers(x, y) {
            result[prefix + i] = Some(prefix + j);
        }
    }
    result
}

/// Matched index pairs of a shortest edit script, or none when the edit
/// distance exceeds `MAX_EDITS` (the whole range then counts as changed).
fn myers(a: &[u32], b: &[u32]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let cap = (a.len() + b.len()).min(MAX_EDITS) as isize;
    let offset = cap + 1;
    let mut v = vec![0isize; 2 * cap as usize + 3];
    // trace[d*d ..][..2d+1] holds V for k in -d..=d after step d.
    let mut trace: Vec<isize> = Vec::new();
    for d in 0..=cap {
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && v[(offset + k - 1) as usize] < v[(offset + k + 1) as usize]) {
                v[(offset + k + 1) as usize]
            } else {
                v[(offset + k - 1) as usize] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(offset + k) as usize] = x;
            if x >= n && y >= m {
                return backtrack(&trace, d, n, m);
            }
            k += 2;
        }
        trace.extend_from_slice(&v[(offset - d) as usize..=(offset + d) as usize]);
    }
    Vec::new()
}

fn backtrack(trace: &[isize], d: isize, n: isize, m: isize) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (1..=d).rev() {
        let prev = &trace[((d - 1) * (d - 1)) as usize..(d * d) as usize];
        let at = |k: isize| prev[(k + d - 1) as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && at(k - 1) < at(k + 1)) { k + 1 } else { k - 1 };
        let prev_x = at(prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        x = prev_x;
        y = prev_y;
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        pairs.push((x as usize, y as usize));
    }
    pairs.reverse();
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn identities() {
        let (b, x) = ("a\nb\nc\n", "a\nX\nc\nd");
        assert_eq!(merge3(b, x, b).text, x);
        assert_eq!(merge3(b, b, x).text, x);
        assert_eq!(merge3(b, x, x).text, x);
        assert_eq!(merge3(b, x, x).conflicts, 0);
    }

    #[test]
    fn edits_on_different_lines_are_both_kept() {
        let r = merge3("1\n2\n3\n4\n5\n", "1\nM\n3\n4\n5\n", "1\n2\n3\nT\n5\n");
        assert_eq!(r.text, "1\nM\n3\nT\n5\n");
        assert_eq!(r.conflicts, 0);
    }

    #[test]
    fn insertions_at_different_places_are_both_kept() {
        let r = merge3("1\n2\n3\n4\n", "0\n1\n2\n3\n4\n", "1\n2\n3\n3.5\n4\n");
        assert_eq!(r.text, "0\n1\n2\n3\n3.5\n4\n");
        assert_eq!(r.conflicts, 0);
    }

    #[test]
    fn same_line_conflict_keeps_mine() {
        let r = merge3("1\n2\n3\n", "1\nmine\n3\n", "1\ntheirs\n3\n");
        assert_eq!(r.text, "1\nmine\n3\n");
        assert_eq!(r.conflicts, 1);
    }

    // A note as it is written: blank lines between paragraphs, no line break
    // after the last line.
    #[test]
    fn edits_apart_by_blank_lines_merge_without_a_final_line_break() {
        let base = "표 위\n\n아랫줄\n\n\n끝줄";
        let r = merge3(base, "표 위\n\n아랫줄\n\n\n끝줄 그리고 더", "표 위\n\n아랫줄(밖)\n\n\n끝줄");
        assert_eq!(r.text, "표 위\n\n아랫줄(밖)\n\n\n끝줄 그리고 더");
        assert_eq!(r.conflicts, 0);
    }

    #[test]
    fn a_file_emptied_outside_keeps_what_was_written_here() {
        let mine = "표 위\n\n아랫줄\n\n\n끝줄 그리고 더";
        let r = merge3("표 위\n\n아랫줄\n\n\n끝줄", mine, "");
        assert_eq!(r.text, mine);
        assert_eq!(r.conflicts, 1);
    }

    #[test]
    fn adjacent_line_edits_merge_without_conflict() {
        let base = lines(0..10);
        let mut mine = base.clone();
        let mut theirs = base.clone();
        mine[5] = "mine five\n".into();
        theirs[6] = "theirs six\n".into();
        let r = merge3(&base.concat(), &mine.concat(), &theirs.concat());
        let mut expected = base.clone();
        expected[5] = mine[5].clone();
        expected[6] = theirs[6].clone();
        assert_eq!(r.text, expected.concat());
        assert_eq!(r.conflicts, 0);
    }

    #[test]
    fn deletion_on_one_side_and_edit_elsewhere() {
        let r = merge3("1\n2\n3\n4\n5\n", "1\n3\n4\n5\n", "1\n2\n3\n4\nT\n");
        assert_eq!(r.text, "1\n3\n4\nT\n");
        assert_eq!(r.conflicts, 0);
        let r = merge3("1\n2\n3\n4\n5\n", "1\n2\n3\n4\nM\n", "1\n3\n4\n5\n");
        assert_eq!(r.text, "1\n3\n4\nM\n");
    }

    #[test]
    fn korean_and_crlf_survive() {
        let base = "제목\r\n첫 줄\r\n둘째 줄\r\n셋째 줄\r\n";
        let mine = "제목\r\n첫 줄 수정\r\n둘째 줄\r\n셋째 줄\r\n";
        let theirs = "제목\r\n첫 줄\r\n둘째 줄\r\n셋째 줄 바깥\r\n";
        let r = merge3(base, mine, theirs);
        assert_eq!(r.text, "제목\r\n첫 줄 수정\r\n둘째 줄\r\n셋째 줄 바깥\r\n");
        assert_eq!(r.conflicts, 0);
    }

    #[test]
    fn missing_trailing_newline() {
        let r = merge3("a\nb\nc", "A\nb\nc", "a\nb\nC");
        assert_eq!(r.text, "A\nb\nC");
        assert_eq!(r.conflicts, 0);
        let r = merge3("a\nb\nc", "a\nB\nc", "a\nb\nc\nd");
        // Theirs turned the unterminated "c" into "c\n" next to mine's edit: one conflict, mine kept.
        assert_eq!(r.text, "a\nB\nc");
        assert_eq!(r.conflicts, 1);
        let r = merge3("a\nb\nc\nd", "a\nB\nc\nd", "a\nb\nc\nd\ne");
        assert_eq!(r.text, "a\nB\nc\nd\ne");
        assert_eq!(r.conflicts, 0);
    }

    #[test]
    fn pseudo_random_cases() {
        let mut seed: u64 = 0x5eed;
        let mut next = |bound: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % bound
        };
        for case in 0..400 {
            let len = 2 + next(30);
            let base = lines(0..len);
            let i = next(len);
            let j = (i + 1 + next(len - 1)) % len;
            let mut mine = base.clone();
            let mut theirs = base.clone();
            mine[i] = format!("mine {case}\n");
            theirs[j] = format!("theirs {case}\n");
            let (b, m, t) = (base.concat(), mine.concat(), theirs.concat());
            assert_eq!(merge3(&b, &m, &b).text, m);
            assert_eq!(merge3(&b, &b, &t).text, t);
            assert_eq!(merge3(&b, &m, &m).text, m);
            let r = merge3(&b, &m, &t);
            let mut expected = base.clone();
            expected[i] = mine[i].clone();
            expected[j] = theirs[j].clone();
            assert_eq!(r.text, expected.concat(), "case {case}: {i} {j}");
            assert_eq!(r.conflicts, 0);
            // Arbitrary junk must never panic.
            let junk: String = (0..next(20)).map(|_| ["x\n", "y", "\n", "a\r\n"][next(4)]).collect();
            merge3(&b, &junk, &t);
            merge3(&junk, &m, &b);
        }
    }

    #[test]
    fn large_input_stays_fast() {
        let base = lines(0..20_000);
        let mut mine = base.clone();
        let mut theirs = base.clone();
        for k in 0..200 {
            mine[k * 100] = format!("mine {k}\n");
            theirs[k * 100 + 50] = format!("theirs {k}\n");
        }
        let started = std::time::Instant::now();
        let r = merge3(&base.concat(), &mine.concat(), &theirs.concat());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        let mut expected = base.clone();
        for k in 0..200 {
            expected[k * 100] = mine[k * 100].clone();
            expected[k * 100 + 50] = theirs[k * 100 + 50].clone();
        }
        assert_eq!(r.text, expected.concat());
        assert_eq!(r.conflicts, 0);
    }
}
