//! Source-preserving edits and presentation metadata for Markdown shortcuts.
use pulldown_cmark::{Event, Tag};
use std::ops::Range;

#[derive(Debug, Clone)]
pub struct BlockLine {
    pub bytes: Range<usize>,
    pub prefix: Range<usize>,
    pub label: Option<String>,
    /// The place of a numbered item in its list, counted from one.
    pub ordinal: Option<u64>,
    /// Which numbered list the item is in: where the list's first line starts.
    pub list: Option<usize>,
    pub quote_depth: usize,
    pub indent: f64,
    pub list_depth: usize,
    pub is_list: bool,
}

/// A `---` line is a rule whatever precedes it. CommonMark reads it under a
/// paragraph line as that paragraph's heading underline; given such a heading's
/// range, return its last line when that line alone would be a rule.
pub fn rule_under_text(source: &str, heading: &Range<usize>) -> Option<Range<usize>> {
    let raw = source.get(heading.clone())?;
    let body = raw.trim_end_matches(['\r', '\n']);
    let start = body.rfind('\n')? + 1;
    let marks = body[start..].trim_matches([' ', '\t']);
    (marks.len() >= 3 && marks.bytes().all(|b| b == b'-')).then(|| heading.start + start..heading.end)
}

/// Every rule line, with its line ending.
pub fn rules(source: &str) -> Vec<Range<usize>> {
    super::parse(source)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Rule => Some(range),
            Event::Start(Tag::Heading { .. }) => rule_under_text(source, &range),
            _ => None,
        })
        .collect()
}

/// A rule is one block: the caret never rests among its hidden marks. Returns
/// where a caret on a rule line belongs, the end of the line above when moving
/// backwards and otherwise the start of the line below.
pub fn rule_caret(source: &str, caret: usize, backwards: bool) -> Option<usize> {
    let rule = rules(source).into_iter().find(|rule| rule.start <= caret && caret < rule.end)?;
    let head = &source[..rule.start];
    let head = head.strip_suffix('\n').unwrap_or(head);
    let above = head.strip_suffix('\r').unwrap_or(head).len();
    let below = source[rule.clone()].ends_with('\n');
    if rule.start > 0 && (backwards || !below) {
        Some(above)
    } else {
        below.then_some(rule.end)
    }
}

/// Undo hands a restored rule back selected, and the highlight covers the
/// line. A selection that holds nothing but one rule becomes a caret below it.
pub fn rule_selection_caret(source: &str, selection: Range<usize>) -> Option<usize> {
    if selection.is_empty() {
        return rule_caret(source, selection.start, false);
    }
    let rule = rules(source).into_iter().find(|rule| rule.start <= selection.start && selection.end <= rule.end)?;
    Some(if source[rule.clone()].ends_with('\n') { rule.end } else { rule_caret(source, rule.start, false)? })
}

/// A numbered list that the lines below may continue.
struct Numbered {
    quotes: usize,
    /// The columns of the first item's marker and of the last item's text.
    indent: usize,
    content: usize,
    next: u64,
    /// Where the first line of the list starts.
    first: usize,
}

/// The list and quote lines of a note, one per line.
///
/// A numbered list starts with `1.` and its items count on from there,
/// whatever numbers the lines carry: that is how a Markdown renderer numbers
/// them. Any other numbered line is text, so a date like `2025. 11. 28.` and
/// a `2.` under a paragraph stay as they were written.
pub fn blocks(source: &str) -> Vec<BlockLine> {
    let excluded: Vec<_> = super::parse(source)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            matches!(
                event,
                Event::Start(Tag::CodeBlock(_) | Tag::Table(_)) | Event::Rule
            )
            .then_some(range)
        })
        .collect();
    blocks_from_excluded(source, &excluded)
}

/// Use the same line pass for the live editor and uncached source edits.
/// The parser reports code, tables and rules in document order.
pub(super) fn blocks_from_excluded(source: &str, excluded: &[Range<usize>]) -> Vec<BlockLine> {
    let mut excluded = excluded.iter().peekable();
    let mut open: Vec<Numbered> = Vec::new();
    let mut after_blank = false;
    let mut result = Vec::new();
    let mut offset = 0;
    for raw in source.split_inclusive('\n') {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        let leading = line
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        while excluded.peek().is_some_and(|r| r.end <= start) {
            excluded.next();
        }
        if let Some(block) = excluded.peek().filter(|r| r.start < offset) {
            // Code, a table or a rule that is not inside an item ends the list.
            if block.start >= start {
                open.retain(|list| leading >= list.content);
            }
            after_blank = false;
            continue;
        }
        let mut pos = leading;
        let mut quotes = 0;
        while line[pos..].starts_with("> ") {
            quotes += 1;
            pos += 2;
        }
        let rest = &line[pos..];
        let blank = rest.trim().is_empty();
        if blank && quotes == 0 {
            after_blank = true;
            continue;
        }
        open.retain(|list| list.quotes == quotes);
        let mut label = None;
        let mut ordinal = None;
        let mut numbered_list = None;
        let mut list = false;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if matches!(rest.as_bytes().first(), Some(b'-' | b'+' | b'*'))
            && rest.as_bytes().get(1) == Some(&b' ')
        {
            // A sibling bullet ends the numbered list. Imported notes
            // often indent child bullets by two spaces, even after '10.'.
            // Keep the parent count just as block moves keep those children.
            open.retain(|list| leading >= list.indent + 2);
            pos += 2;
            label = Some("•".into());
            list = true;
        } else if (1..=9).contains(&digits)
            && matches!(rest.as_bytes().get(digits), Some(b'.' | b')'))
            && rest.as_bytes().get(digits + 1) == Some(&b' ')
        {
            open.retain(|list| list.indent <= leading);
            let content = leading + digits + 2;
            let place = match open.last_mut().filter(|list| leading < list.content) {
                Some(list) => {
                    list.next += 1;
                    list.content = content;
                    Some((list.first, list.next - 1))
                }
                None if rest[..digits].parse() == Ok(1u64) => {
                    open.push(Numbered { quotes, indent: leading, content, next: 2, first: start });
                    Some((start, 1))
                }
                None => None,
            };
            if let Some((first, place)) = place {
                label = Some(format!("{place}{}", rest.as_bytes()[digits] as char));
                ordinal = Some(place);
                numbered_list = Some(first);
                pos += digits + 2;
                list = true;
            }
        }
        if !list && !blank {
            // Text that begins a block of its own left of an item's text ends
            // the list. A line right under an item is still that item's.
            let hashes = rest.bytes().take_while(|b| *b == b'#').count();
            let heading = (1..=6).contains(&hashes) && matches!(rest.as_bytes().get(hashes), None | Some(b' '));
            if after_blank || heading {
                open.retain(|list| leading >= list.content);
            }
        }
        after_blank = blank;
        if !list && quotes == 0 {
            continue;
        }
        while line.as_bytes().get(pos) == Some(&b' ') {
            pos += 1;
        }
        if list
            && ["[ ] ", "[x] ", "[X] "]
                .iter()
                .any(|s| line[pos..].starts_with(s))
        {
            label = None;
            pos += 4;
        }
        let label_width = label
            .as_ref()
            .map_or(26.0, |s| (s.chars().count() as f64 * 10.0 + 4.0).max(24.0));
        result.push(BlockLine {
            bytes: start..offset,
            prefix: start..start + pos,
            label,
            ordinal,
            list: numbered_list,
            quote_depth: quotes,
            list_depth: leading / 2,
            is_list: list,
            indent: leading as f64 * 8.0
                + quotes as f64 * 20.0
                + if list { label_width } else { 4.0 },
        });
    }
    result
}

/// The blank line that starts at `below`, with its line break.
fn blank_line(source: &str, below: usize) -> Option<Range<usize>> {
    let line = source[below..].split_inclusive('\n').next()?;
    (line.ends_with('\n') && line.trim().is_empty()).then_some(below..below + line.len())
}

/// The blank line under each quote of `blocks`, which are the lines of
/// `source`. Markdown needs it: without it the line below is read as more
/// of the quote, and a table there is no table. The note does not show it
/// and counts it to the quote. One that ends the note is not among them
/// (see `quote_tail`).
pub fn quote_gaps(source: &str, blocks: &[BlockLine]) -> Vec<Range<usize>> {
    blocks.iter()
        .filter(|block| block.quote_depth > 0)
        .filter_map(|block| blank_line(source, block.bytes.end).filter(|gap| gap.end < source.len()))
        .collect()
}

/// Where the writer types when the note ends in a quote: the start of the
/// empty line under it, which is the blank line that ends the note or, with
/// none, the empty last line. That blank line is shown, unlike the others
/// under quotes: TextKit hangs the empty last line a line's height below a
/// line break that stands alone, however low that line is, so a caret
/// under a hidden one would not stand where its text appears.
pub fn quote_tail(source: &str, blocks: &[BlockLine]) -> Option<usize> {
    let quote = blocks.last().filter(|block| block.quote_depth > 0 && source[block.bytes.clone()].ends_with('\n'))?;
    let below = quote.bytes.end;
    (below == source.len() || blank_line(source, below).is_some_and(|line| line.end == source.len())).then_some(below)
}

pub struct Edit {
    pub range: Range<usize>,
    pub replacement: String,
    pub selection: Range<usize>,
}

pub fn wrap(source: &str, selection: Range<usize>, open: &str, close: &str) -> Option<Edit> {
    let content = source.get(selection.clone())?;
    if content.contains(['\r', '\n']) {
        return None;
    }
    // Emphasis has to hug its text: `** 굵게 **` stays literal. Spaces at the
    // ends of the selection stay outside the marks.
    let trimmed = content.trim_matches([' ', '\t']);
    if trimmed.is_empty() {
        return None;
    }
    let lead = content.len() - content.trim_start_matches([' ', '\t']).len();
    let selection = selection.start + lead..selection.start + lead + trimmed.len();
    let content = trimmed;
    let mark = open.as_bytes()[0];
    let repeated = open == close && open.bytes().all(|b| b == mark);
    // Marks made of one repeated character are told apart by the length of
    // the run: `**x**` is bold and not italic, `***x***` is both.
    let has = |run: usize| match (mark, open.len()) {
        (b'*', 1) => run % 2 == 1,
        _ => run >= open.len(),
    };
    let around = if repeated {
        has(source[..selection.start].bytes().rev().take_while(|b| *b == mark).count())
            && has(source[selection.end..].bytes().take_while(|b| *b == mark).count())
    } else {
        source[..selection.start].ends_with(open) && source[selection.end..].starts_with(close)
    };
    let inside = content.len() >= open.len() + close.len()
        && if repeated {
            has(content.bytes().take_while(|b| *b == mark).count())
                && has(content.bytes().rev().take_while(|b| *b == mark).count())
        } else {
            content.starts_with(open) && content.ends_with(close)
        };
    // Accept both a selection of visible content and a selection including markers.
    let (range, body, adding) = if around {
        (
            selection.start - open.len()..selection.end + close.len(),
            content,
            false,
        )
    } else if inside {
        (
            selection.clone(),
            &content[open.len()..content.len() - close.len()],
            false,
        )
    } else {
        (selection.clone(), content, true)
    };
    let replacement = if adding {
        format!("{open}{body}{close}")
    } else {
        body.into()
    };
    let start = range.start + if adding { open.len() } else { 0 };
    Some(Edit {
        range,
        replacement,
        selection: start..start + body.len(),
    })
}

/// Turn the selected lines into paragraphs (0), headings (1 to 3), tasks (4),
/// bullets (5), numbered items (6) or one code block (8). Lines that all have
/// the kind already go back to paragraphs.
pub fn block_edit(source: &str, selection: Range<usize>, kind: u8) -> Option<Edit> {
    source.get(selection.clone())?;
    if !matches!(kind, 0..=6 | 8) {
        return None;
    }
    let start = source[..selection.start].rfind('\n').map_or(0, |n| n + 1);
    let tail = if selection.end > selection.start && source[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        selection.end
    };
    let end = source[tail..].find('\n').map_or(source.len(), |n| tail + n);
    if kind == 8 {
        // Keep the existing line endings, including the break after this block.
        let newline = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let end = end - usize::from(source[start..end].ends_with('\r') && end < source.len());
        let caret = start + "```text".len() + newline.len();
        return Some(Edit {
            range: start..end,
            replacement: format!("```text{newline}{}{newline}```", &source[start..end]),
            selection: caret..caret,
        });
    }
    let lines = super::block_lines(source);
    let mut index = lines.partition_point(|b| b.bytes.start < start);
    let mut position = start;
    // Prefix, text, kind. Look up each line once even on a long selection.
    let mut rows = Vec::new();
    for raw in source[start..end].split('\n') {
        let (prefix, has) =
            if let Some(block) = lines.get(index).filter(|b| b.bytes.start == position) {
                index += 1;
                let prefix = &raw[..block.prefix.end - position];
                let has = if !block.is_list {
                    0
                } else if prefix.trim_end().ends_with(']') {
                    4
                } else if block.ordinal.is_some() {
                    6
                } else {
                    5
                };
                (prefix.len(), has)
            } else {
                let n = raw.bytes().take_while(|b| *b == b'#').count();
                if (1..=6).contains(&n) && raw.as_bytes().get(n) == Some(&b' ') {
                    (n + 1, if n <= 3 { n as u8 } else { u8::MAX })
                } else {
                    (0, 0)
                }
            };
        rows.push((&raw[..prefix], &raw[prefix..], has));
        position += raw.len() + 1;
    }

    // Empty items still have a kind. A blank paragraph between items stays blank.
    let written =
        |prefix: &str, body: &str| rows.len() == 1 || !prefix.is_empty() || !body.trim().is_empty();
    let mut kinds = rows
        .iter()
        .filter(|(p, b, _)| written(p, b))
        .map(|row| row.2);
    let kind = if kinds.next() == Some(kind) && kinds.all(|k| k == kind) {
        0
    } else {
        kind
    };

    let mut number = 0;
    let mut replacement = String::with_capacity(end - start);
    let mut after = selection.clone();
    let mut at = start;
    for &(old, body, has) in &rows {
        if at != start {
            replacement.push('\n');
        }
        if written(old, body) {
            // Keep existing task states in mixed selections. A change between
            // bullets and tasks also keeps children under their original parent.
            if kind == has && matches!(kind, 4 | 5) {
                replacement.push_str(old);
            } else {
                if matches!(kind, 4 | 5) && matches!(has, 4 | 5) {
                    let indent = old.len() - old.trim_start_matches([' ', '\t']).len();
                    replacement.push_str(&old[..indent]);
                }
                match kind {
                    1 => replacement.push_str("# "),
                    2 => replacement.push_str("## "),
                    3 => replacement.push_str("### "),
                    4 => replacement.push_str("- [ ] "),
                    5 => replacement.push_str("- "),
                    6 => {
                        use std::fmt::Write;
                        number += 1;
                        write!(replacement, "{number}. ").unwrap();
                    }
                    _ => {}
                }
            }
        }
        // Keep the caret or both ends of the selection on the same text.
        // Positions within the old marker belong at the new text start.
        let body_start = at + old.len();
        let body_end = body_start + body.len();
        for (before, offset) in [
            (selection.start, &mut after.start),
            (selection.end, &mut after.end),
        ] {
            if (at..=body_end).contains(&before) {
                *offset = start + replacement.len() + before.saturating_sub(body_start);
            }
        }
        replacement.push_str(body);
        at = body_end + 1;
    }
    if selection.end > end {
        // Selecting through the final newline excludes the next line.
        after.end = start + replacement.len() + (selection.end - end);
    }
    Some(Edit {
        range: start..end,
        replacement,
        selection: after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_empty_markers_and_code_table_exclusions() {
        for source in ["- ", "* ", "+ ", "1. ", "> "] {
            let b = blocks(source);
            assert_eq!(b.len(), 1, "{source}");
            assert_eq!(b[0].prefix, 0..source.len());
            assert!(b[0].indent >= 24.0);
        }
        assert!(blocks("```\n- code\n> code\n```\n\n    - code\n\n---\n").is_empty());
        assert!(blocks("| a | b |\n| --- | --- |\n| c | d |\n").is_empty());
        assert_eq!(blocks("text\n1) ")[0].label.as_deref(), Some("1)"));
        assert_eq!(blocks("> > quote")[0].quote_depth, 2);
    }
    /// A-3, M-3, L-1. A numbered list starts with `1.`; its items count on
    /// from there whatever the lines say, and other numbered lines are text.
    #[test]
    fn a_numbered_list_starts_with_one_and_counts_its_items() {
        let labels = |source: &str| -> Vec<String> {
            blocks(source).into_iter().map(|b| format!("{}{}", " ".repeat(b.list_depth), b.label.unwrap_or_default())).collect()
        };
        for text in ["2025. 11. 28. 회의록", "글\n2. 항목", "3. 셋\n4. 넷", "1. 하나\n\n글\n\n2. 둘"] {
            let found = labels(text);
            assert!(found.iter().all(|label| label == "1."), "{text:?} shows {found:?}");
        }
        // An item added in the middle or taken out leaves the count whole.
        assert_eq!(labels("1. a\n2. \n2. b"), ["1.", "2.", "3."]);
        assert_eq!(labels("1. a\n3. c"), ["1.", "2."]);
        assert_eq!(labels("1) a\n5) b"), ["1)", "2)"]);
        // A line right under an item, a blank line and the item's own
        // paragraph leave the list open; a heading or code ends it.
        assert_eq!(labels("1. a\n글\n2. b\n\n3. c\n\n   이어지는 문단\n\n4. d"), ["1.", "2.", "3.", "4."]);
        assert_eq!(labels("1. a\n## 제목\n2. b"), ["1."]);
        assert_eq!(labels("1. a\n```\ncode\n```\n2. b"), ["1."]);
        assert_eq!(labels("1. a\n   ```\n\n   code\n   ```\n2. b"), ["1.", "2."]);
        // An item under another starts its own count at the text of its
        // parent; two columns under `1.` is the same list.
        assert_eq!(labels("1. 부모\n   1. 자식\n   2. 자식\n2. 다음"), ["1.", " 1.", " 2.", "2."]);
        assert_eq!(labels("1. 부모\n  2. 자식"), ["1.", " 2."]);
        assert_eq!(labels("- 불릿\n  1. 하나\n  2. 둘\n- 불릿\n  1. 다시"), ["•", " 1.", " 2.", "•", " 1."]);
        assert_eq!(labels("1. a\n- b\n2. c"), ["1.", "•"]);
        assert_eq!(labels("1. 부모\n  - [x] 자식\n  - [ ] 복습\n2. 다음"), ["1.", " ", " ", "2."]);
        assert_eq!(labels("1. 부모\r\n  * 자식\r\n2. 다음"), ["1.", " •", "2."]);
        assert_eq!(labels("> 1. 인용\n> 2. 인용\n3. 밖"), ["1.", "2."]);
        assert_eq!(blocks("1. [ ] 할 일\n2. [x] 한 일").iter().map(|b| b.ordinal).collect::<Vec<_>>(), [Some(1), Some(2)]);
    }
    /// S-9, S-11, S-12. Blank lines stay blank, code keeps its lines as they
    /// are, and the kind the lines already have is taken off again.
    #[test]
    fn block_shortcuts_keep_blank_lines_and_toggle() {
        let apply = |source: &str, kind: u8| {
            let edit = block_edit(source, 0..source.len(), kind).unwrap();
            let mut result = source.to_string();
            result.replace_range(edit.range, &edit.replacement);
            result
        };
        assert_eq!(apply("가\n\n나", 5), "- 가\n\n- 나");
        assert_eq!(apply("가\n\n나", 6), "1. 가\n\n2. 나");
        assert_eq!(apply("가\n\n나", 2), "## 가\n\n## 나");
        assert_eq!(apply("", 5), "- ");
        assert_eq!(apply("- name: a\n# 설명\n+ 더한 줄", 8), "```text\n- name: a\n# 설명\n+ 더한 줄\n```");
        assert_eq!(apply("## 제목", 2), "제목");
        assert_eq!(apply("## 제목", 1), "# 제목");
        assert_eq!(apply("- 가\n- 나", 5), "가\n나");
        assert_eq!(apply("- 가\n나", 5), "- 가\n- 나");
        assert_eq!(apply("- [ ] 가\n- [x] 나", 4), "가\n나");
        assert_eq!(apply("1. 가\n2. 나", 6), "가\n나");
        assert_eq!(apply("#### 넷", 4), "- [ ] 넷");
        assert_eq!(apply("- [ ] ", 4), "");
        assert_eq!(
            apply("- [x] 완료\n  + 자식\n글", 4),
            "- [x] 완료\n  - [ ] 자식\n- [ ] 글"
        );
        assert_eq!(apply("- [x] 완료\n  - [ ] 자식", 5), "- 완료\n  - 자식");
        assert_eq!(apply("앞\r\n뒤\r\n", 8), "```text\r\n앞\r\n뒤\r\n```\r\n");
    }

    #[test]
    fn block_shortcuts_keep_selection_on_the_same_text() {
        for newline in ["\n", "\r\n"] {
            let source = ["머리", "가😀나", "둘째 항목", "끝"].join(newline);
            let at = source.find('😀').unwrap();
            let edit = block_edit(&source, at..at, 2).unwrap();
            assert_eq!(edit.selection, at + 3..at + 3);
            for end in [source.find("항목").unwrap(), source.find('끝').unwrap()] {
                let edit = block_edit(&source, at..end, 4).unwrap();
                let mut converted = source.clone();
                converted.replace_range(edit.range, &edit.replacement);
                assert_eq!(
                    converted,
                    ["머리", "- [ ] 가😀나", "- [ ] 둘째 항목", "끝"].join(newline)
                );
                assert_eq!(edit.selection, at + 6..end + 12);
                let edit = block_edit(&converted, edit.selection, 4).unwrap();
                converted.replace_range(edit.range, &edit.replacement);
                assert_eq!(converted, source);
                assert_eq!(edit.selection, at..end);
            }
        }
    }
    #[test]
    fn rules_are_whole_blocks_for_the_caret() {
        let source = "본문\n---\n뒤";
        let rule = source.find("---").unwrap();
        assert_eq!(rules(source), vec![rule..rule + 4]);
        for caret in rule..rule + 4 {
            assert_eq!(rule_caret(source, caret, false), Some(rule + 4));
            assert_eq!(rule_caret(source, caret, true), Some(rule - 1));
        }
        assert_eq!(rule_caret(source, rule + 4, true), None);
        assert_eq!(rule_caret(source, rule - 1, false), None);
        // CRLF: the line above ends before its \r\n.
        assert_eq!(rule_caret("가\r\n\r\n***\r\n나", 7, true), Some(5));
        // First line: nothing above, so the caret stays below.
        assert_eq!(rule_caret("---\n뒤", 1, true), Some(4));
        // Last line without an ending: nothing below.
        assert_eq!(rule_caret("앞\n\n---", 6, false), Some(4));
        assert_eq!(rule_caret("---", 1, false), None);
        assert_eq!(rule_caret("```\n---\n```\n", 5, false), None);
        assert_eq!(rule_caret("본문\n--\n", 8, false), None);
        assert_eq!(rule_selection_caret(source, rule..rule + 4), Some(rule + 4));
        assert_eq!(rule_selection_caret(source, rule..rule + 3), Some(rule + 4));
        assert_eq!(rule_selection_caret(source, rule + 1..rule + 1), Some(rule + 4));
        assert_eq!(rule_selection_caret(source, rule - 1..rule + 4), None);
        assert_eq!(rule_selection_caret(source, rule..source.len()), None);
        assert_eq!(rule_selection_caret(source, 0..3), None);
    }

    #[test]
    fn unicode_toggle_and_multiple_lines() {
        let a = wrap("한글 😀", 0..11, "~~", "~~").unwrap();
        assert_eq!(a.replacement, "~~한글 😀~~");
        let b = wrap(&a.replacement, a.selection, "~~", "~~").unwrap();
        assert_eq!(b.replacement, "한글 😀");
        assert!(wrap("a\nb", 0..3, "**", "**").is_none());
        let e = block_edit("# 첫째\n- 둘째", 0.."# 첫째\n- 둘째".len(), 6).unwrap();
        assert_eq!(e.replacement, "1. 첫째\n2. 둘째");
    }
}
