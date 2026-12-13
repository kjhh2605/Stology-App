//! Source-based arrow shortcuts and structural selection. All offsets are UTF-8.
use pulldown_cmark::{Event, Tag};
use std::ops::Range;

/// Complete an isolated arrow token on Space. Never rewrite pasted text, code,
/// link destinations, escaped tokens, or a suffix of a longer operator.
pub fn arrow(source: &str, caret: usize) -> Option<(Range<usize>, &'static str)> {
    let before = source.get(..caret)?;
    let start = before
        .rfind(char::is_whitespace)
        .map_or(0, |n| n + before[n..].chars().next().unwrap().len_utf8());
    let replacement = match &source[start..caret] {
        "->" | "-->" => "→ ",
        "<-" | "<--" | "←-" => "← ",
        "<->" | "<-->" | "←>" => "↔ ",
        "=>" | "==>" => "⇒ ",
        // `<=` alone is "less than or equal": only the long form is an arrow.
        "<==" => "⇐ ",
        "<=>" | "<==>" | "⇐>" => "⇔ ",
        _ => return None,
    };
    // Also covers unfinished backticks, links and HTML while they are typed.
    let line = before.rsplit('\n').next().unwrap_or("");
    if line.contains('`') || line.contains("](") || line.contains("<!--") {
        return None;
    }
    if super::parse(source)
        .into_offset_iter()
        .any(|(event, range)| {
            matches!(
                event,
                Event::Code(_)
                    | Event::Html(_)
                    | Event::InlineHtml(_)
                    | Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. })
            ) && range.start <= start
                && caret <= range.end
        })
    {
        return None;
    }
    Some((start..caret, replacement))
}

/// Convert a just-typed operator without consuming a following space. Accept
/// continuations of an already converted left arrow so <-> remains typeable.
pub fn typed_arrow(source: &str, caret: usize, input: &str) -> Option<(Range<usize>, &'static str)> {
    if !matches!(input, ">" | "-" | "=") { return None; }
    let mut candidate = source.to_owned();
    candidate.get(..caret)?;
    candidate.insert_str(caret, input);
    let (range, replacement) = arrow(&candidate, caret + input.len())?;
    Some((range.start..caret, replacement.trim_end()))
}

/// Commit a newly typed thematic break and leave an editable paragraph below.
pub fn typed_rule(source: &str, caret: usize, input: &str) -> Option<&'static str> {
    if input != "-" { return None; }
    let before = source.get(..caret)?;
    let start = before.rfind('\n').map_or(0, |n| n + 1);
    if &source[start..caret] != "--" { return None; }
    let after = source.get(caret..)?;
    if !after.is_empty() && !after.starts_with(['\r', '\n']) { return None; }
    let mut candidate = source.to_owned();
    candidate.insert(caret, '-');
    if !super::markdown_shortcuts::rules(&candidate).iter().any(|rule| rule.start == start) {
        return None;
    }
    Some(if source.contains("\r\n") { "-\r\n" } else { "-\n" })
}

fn trimmed(source: &str, range: Range<usize>) -> Range<usize> {
    let raw = &source[range.clone()];
    let start = range.start + raw.len() - raw.trim_start().len();
    start..start + raw.trim().len()
}

/// The line a byte offset is on, without its line break.
fn line_at(source: &str, at: usize) -> Range<usize> {
    let start = source[..at].rfind('\n').map_or(0, |n| n + 1);
    start..at + source[at..].find('\n').unwrap_or(source.len() - at)
}

/// Emoji, arrows and other signs. Punctuation and the keyboard's own marks
/// are not signs: Markdown writes its hidden syntax with them.
fn sign(ch: char) -> bool {
    !(ch.is_ascii() || ch.is_alphanumeric() || ch.is_whitespace())
        && !matches!(
            ch,
            '¡' | '§' | '«' | '¶' | '·' | '»' | '¿'
                | '\u{2000}'..='\u{206F}'
                | '\u{3000}'..='\u{303F}'
                | '\u{FE00}'..='\u{FE1F}'
                | '\u{FE30}'..='\u{FE6F}'
                | '\u{FF00}'..='\u{FF65}'
        )
}

/// The word a caret touches, or else the sign it touches. AppKit reads a
/// caret as the character after it, so at the end of a word `after` is the
/// spacing, punctuation or line break that follows; `before` is its reading
/// of the character in front.
pub fn caret_word(source: &str, caret: usize, after: Range<usize>, before: Range<usize>) -> Option<Range<usize>> {
    let kinds: [fn(char) -> bool; 2] = [char::is_alphanumeric, sign];
    kinds.into_iter().find_map(|kind| {
        [&after, &before].into_iter().find(|range| {
            range.start <= caret
                && caret <= range.end
                && source.get((*range).clone()).is_some_and(|text| text.chars().any(kind))
        })
    }).cloned()
}

/// Pick the smallest strictly enclosing range that holds more than spacing.
/// `word` comes from AppKit's Unicode-aware word selection, so composed
/// characters are never split here.
pub fn expand(source: &str, selection: Range<usize>, word: Range<usize>) -> Option<Range<usize>> {
    enclosing(source, selection, word, 0..source.len())
}

/// What one ⌘D selects next.
#[derive(Debug, PartialEq)]
pub enum Grown {
    Text(Range<usize>),
    /// Indices of the note's blocks, selected as blocks.
    Blocks(Range<usize>),
}

/// Text grows up to the whole content of the blocks it touches; after that
/// the blocks themselves are selected, then the blocks of the structure
/// around them, and last the text of the whole note. `blocks` are the note's
/// blocks in order, `selected` the indices of those selected as blocks.
pub fn grow(source: &str, selection: Range<usize>, word: Range<usize>, blocks: &[Range<usize>], selected: &[usize]) -> Option<Grown> {
    let whole = 0..source.len();
    let reached = |range: &Range<usize>| {
        let first = blocks.partition_point(|block| block.end <= range.start);
        first..blocks.partition_point(|block| block.start < range.end).max(first)
    };
    if let (Some(first), Some(last)) = (selected.first(), selected.last()) {
        let rest_is_blank = |set: &Range<usize>| {
            (0..blocks.len()).all(|index| set.contains(&index) || source[blocks[index].clone()].trim().is_empty())
        };
        let around = super::parse(source)
            .into_offset_iter()
            .filter(|(event, _)| matches!(event, Event::Start(_)))
            .map(|(_, range)| reached(&trimmed(source, range)))
            .filter(|set| set.start <= *first && *last < set.end && set.len() > selected.len() && !rest_is_blank(set))
            .min_by_key(|set| set.len());
        return Some(around.map_or(Grown::Text(whole), Grown::Blocks));
    }
    source.get(selection.clone())?;
    if selection == whole {
        return None;
    }
    let touched = reached(&if selection.is_empty() { line_at(source, selection.start) } else { selection.clone() });
    if touched.is_empty() {
        return None;
    }
    let content = trimmed(source, blocks[touched.start].start..blocks[touched.end - 1].end);
    if content.is_empty() {
        return None;
    }
    // The text of the whole note comes last, unless it is the word itself.
    let text = enclosing(source, selection, word.clone(), content).filter(|range| *range != whole || *range == word);
    Some(text.map_or(Grown::Blocks(touched), Grown::Text))
}

/// The smallest range inside `within` that strictly encloses the selection
/// and holds more than spacing. A caret on an empty line encloses nothing.
fn enclosing(source: &str, selection: Range<usize>, word: Range<usize>, within: Range<usize>) -> Option<Range<usize>> {
    source.get(selection.clone())?;
    if selection.is_empty() && source[line_at(source, selection.start)].trim().is_empty() {
        return None;
    }
    let offered = |range: &Range<usize>| {
        source.get(range.clone()).is_some_and(|text| {
            // A caret after a line break stands on the next line.
            let next_line = selection.is_empty() && selection.start == range.end && text.ends_with('\n');
            !text.trim().is_empty() && !next_line
        }) && within.start <= range.start
            && range.end <= within.end
            && range.start <= selection.start
            && selection.end <= range.end
    };
    if selection.is_empty() && offered(&word) {
        return Some(word);
    }
    let mut candidates = vec![word, 0..source.len()];
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut escaped = false;
    for (offset, ch) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        // Apostrophes within words are not paired quotation marks.
        if ch == '\''
            && source[..offset]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
            && source[offset + 1..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric)
        {
            continue;
        }
        // Markdown backticks are parsed below; treating triple fences as a
        // quote would hide every pair of parentheses in their code body.
        let quote = matches!(ch, '\'' | '"');
        if quote && stack.last().is_some_and(|(open, _)| *open == ch) {
            let (_, start) = stack.pop().unwrap();
            candidates.push(start + ch.len_utf8()..offset);
            candidates.push(start..offset + ch.len_utf8());
        } else if stack
            .last()
            .is_some_and(|(open, _)| matches!(open, '\'' | '"'))
        {
            continue;
        } else if matches!(ch, '(' | '[' | '{') || quote {
            stack.push((ch, offset));
        } else if let Some(expected) = match ch {
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            _ => None,
        } {
            if stack.last().is_some_and(|(open, _)| *open == expected) {
                let (_, start) = stack.pop().unwrap();
                candidates.push(trimmed(source, start + 1..offset));
                candidates.push(start..offset + 1);
            }
        }
    }
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let end = start + line.len();
        candidates.push(trimmed(source, start..end));
        candidates.push(start..end);
        let mut sentence = start;
        for (index, ch) in line.char_indices() {
            let boundary = index + ch.len_utf8();
            if matches!(ch, '.' | '!' | '?' | '。' | '！' | '？')
                && (boundary == line.len() || line[boundary..].starts_with(char::is_whitespace))
            {
                candidates.push(trimmed(source, sentence..start + boundary));
                sentence = start + boundary;
            }
        }
        candidates.push(trimmed(source, sentence..end));
        start = end;
    }
    for (event, range) in super::parse(source).into_offset_iter() {
        if matches!(event, Event::Code(_)) {
            let raw = &source[range.clone()];
            let ticks = raw.bytes().take_while(|b| *b == b'`').count();
            if ticks > 0 && raw.len() >= ticks * 2 {
                candidates.push(trimmed(source, range.start + ticks..range.end - ticks));
            }
        }
        if matches!(event, Event::Start(_) | Event::Text(_) | Event::Code(_)) {
            candidates.push(trimmed(source, range.clone()));
            candidates.push(range);
        }
    }
    candidates
        .into_iter()
        .filter(|range| offered(range) && *range != selection)
        .min_by_key(|range| (range.len(), range.start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_and_literal_contexts() {
        for (token, expected) in [
            ("->", "→ "),
            ("<-", "← "),
            ("<->", "↔ "),
            ("-->", "→ "),
            ("<-->", "↔ "),
            ("=>", "⇒ "),
            ("<==", "⇐ "),
            ("<=>", "⇔ "),
        ] {
            let source = format!("한글 😀 {token}");
            let (range, replacement) = arrow(&source, source.len()).unwrap();
            assert_eq!(&source[range], token);
            assert_eq!(replacement, expected);
        }
        for source in [
            "word->",
            "\\->",
            "--->",
            "` ->",
            "` -> `",
            "```rust\n->",
            "~~~\n->",
            "    ->",
            "[link](https://example.com/ ->",
            "<!-- ->",
        ] {
            assert!(arrow(source, source.len()).is_none(), "{source}");
        }
        assert!(arrow("한글", 1).is_none());
    }

    #[test]
    fn immediate_arrows_allow_bidirectional_continuation() {
        // "Less than or equal" is not an arrow; the arrows around it still are.
        assert!(arrow("a <=", 4).is_none());
        assert!(typed_arrow("a <", 3, "=").is_none());
        for (keys, expected) in [("->", "→"), ("<->", "↔"), ("<-->", "↔"), ("<=>", "⇔"), ("<==", "⇐"), ("<==>", "⇔"), ("-->", "→")] {
            let mut source = String::from("한글 😀 ");
            for key in keys.chars() {
                if let Some((range, replacement)) = typed_arrow(&source, source.len(), &key.to_string()) {
                    source.replace_range(range, replacement);
                } else { source.push(key); }
            }
            assert_eq!(source, format!("한글 😀 {expected}"));
        }
        for source in ["word-", "`-", "```rust\n-", "\\-"] {
            assert!(typed_arrow(source, source.len(), ">").is_none());
        }
    }

    #[test]
    fn typed_rule_moves_into_a_new_paragraph_only_for_a_thematic_break() {
        for source in ["--", "한글 😀\n\n--", "paragraph\n--", "![a](a.png)\n--"] {
            let insert = typed_rule(source, source.len(), "-").unwrap();
            assert_eq!(format!("{source}{insert}text"), format!("{source}-\ntext"));
        }
        for source in ["```\n--", "    --", "`--", "word--"] {
            assert!(typed_rule(source, source.len(), "-").is_none());
        }
        assert!(typed_rule("--tail", 2, "-").is_none());
        assert!(typed_rule("--", 2, "---").is_none());
        assert_eq!(typed_rule("a\r\n\r\n--", 7, "-"), Some("-\r\n"));
    }

    #[test]
    fn grows_word_brackets_sentence_paragraph_document() {
        let source = "Say (hello world). Next sentence.\nSame paragraph.\n\nLast.";
        let mut selection = 7..7;
        let word = 5..10;
        for expected in [
            "hello",
            "hello world",
            "(hello world)",
            "Say (hello world).",
            "Say (hello world). Next sentence.",
            "Say (hello world). Next sentence.\n",
            "Say (hello world). Next sentence.\nSame paragraph.",
            "Say (hello world). Next sentence.\nSame paragraph.\n",
            source,
        ] {
            selection = expand(source, selection, word.clone()).unwrap();
            assert_eq!(&source[selection.clone()], expected);
        }
        assert_eq!(expand(source, selection, word), None);
    }

    #[test]
    fn arbitrary_selection_unicode_and_empty_edges() {
        let source = "한글 😀 (안녕 세상)\n\n끝";
        let start = source.find("안녕").unwrap();
        assert_eq!(
            expand(source, start..start, start..start + "안녕".len()),
            Some(start..start + "안녕".len())
        );
        let selected = start..start + "안녕 세".len();
        let next = expand(source, selected.clone(), selected).unwrap();
        assert_eq!(&source[next], "안녕 세상");
        assert!(expand(source, 1..1, 0..0).is_none());
        assert!(expand("", 0..0, 0..0).is_none());
        assert_eq!(expand("abc", 3..3, 0..3), Some(0..3));
    }

    /// `after` and `before` are the ranges AppKit gives for the caret and for
    /// the character in front of it (examples/selection-expand-smoke.rs).
    #[test]
    fn caret_takes_the_word_it_touches_and_never_spacing_alone() {
        let pick = |marked: &str, after: &str, before: &str| {
            let caret = marked.find('|').unwrap();
            let source = marked.replacen('|', "", 1);
            let ending = |text: &str| caret - text.len()..caret;
            let word = caret_word(&source, caret, caret..caret + after.len(), ending(before)).unwrap_or(caret..caret);
            expand(&source, caret..caret, word).map(|range| source[range].to_string())
        };
        let selects = |marked: &str, after: &str, before: &str, expected: &str| {
            assert_eq!(pick(marked, after, before).as_deref(), Some(expected), "{marked:?}");
        };
        // The space after a word, in Korean and English.
        selects("세포| 호흡은 중요하다", " ", "세포", "세포");
        selects("cell| respiration matters", " ", "cell", "cell");
        // Punctuation after a word.
        selects("세포 호흡|, 그리고 광합성.", ",", "호흡", "호흡");
        selects("(cell respiration|) matters", ")", "respiration", "respiration");
        // The end of a line and of the note.
        selects("세포 호흡|\n다음 줄", "\n", "호흡", "호흡");
        selects("first line|\nsecond", "\n", "line", "line");
        selects("다음 줄|", "", "줄", "줄");
        // In front of a word the caret reads forwards, as before.
        selects("세포 |호흡은 중요하다", "호흡은", " ", "호흡은");
        // Punctuation is not a word: the smallest structure around the caret.
        selects("세포 호흡은 중요하다.|\n다음 줄", "\n", ".", "세포 호흡은 중요하다.");
        selects("cell,| respiration", " ", ",", "cell, respiration");
        selects("cell  |  respiration", "  ", "  ", "cell    respiration");
        selects("**굵게**|\n다음 줄", "\n", "*", "**굵게**");
        // A line break before the caret leaves the line above out of reach.
        selects("짧게\n|(긴 괄호 문장)", "(", "\n", "(긴 괄호 문장)");
        // A sign the caret touches is taken alone, on either side of it.
        selects("다음 |→ 단계", "→", " ", "→");
        selects("다음 →| 단계", " ", "→", "→");
        selects("좋아요 😀|", "", "😀", "😀");
        selects("끝 ❤️|\n다음", "\n", "❤️", "❤️");
        selects("30|°", "°", "30", "30");
        // A word beside the sign comes first.
        selects("세포|→", "→", "세포", "세포");
        selects("→|세포", "세포", "→", "세포");
        // An empty line holds nothing, in a code block as well.
        for (marked, after, before) in [
            ("앞 문단\n|\n뒤 문단", "\n", "\n"),
            ("앞 문단\n|", "", "\n"),
            ("앞\n\n```rust\na\n|\nb\n```\n\n뒤", "\n", "\n"),
            ("|\n\n", "\n", ""),
            ("가\n  |  \n나", "  ", "  "),
        ] {
            assert_eq!(pick(marked, after, before), None, "{marked:?}");
        }
        // A hand-made selection of spacing grows to text as well.
        assert_eq!(expand("가  나", 3..5, 3..5), Some(0..8));
    }

    /// ⌘D pressed until nothing changes, as the editor applies each step: a
    /// block selection leaves a caret where the text selection ended.
    fn presses(source: &str, caret: usize, word: Range<usize>, mut selected: Vec<usize>) -> Vec<String> {
        let mut start = 0;
        let blocks: Vec<Range<usize>> = source.split_inclusive('\n').map(|line| {
            start += line.len();
            start - line.len()..start
        }).collect();
        let mut selection = caret..caret;
        let mut seen = Vec::new();
        while let Some(step) = grow(source, selection.clone(), word.clone(), &blocks, &selected) {
            assert!(seen.len() < 20, "{seen:?}");
            match step {
                Grown::Text(range) => {
                    selected.clear();
                    seen.push(source[range.clone()].to_string());
                    selection = range;
                }
                Grown::Blocks(indices) => {
                    seen.push(format!("blocks {indices:?}"));
                    selection = selection.end..selection.end;
                    selected = indices.collect();
                }
            }
        }
        seen
    }

    #[test]
    fn text_grows_to_its_block_then_blocks_grow_to_the_note() {
        let source = "Say (hello world). Next sentence.\nSame paragraph.\n\nLast.";
        assert_eq!(presses(source, 7, 5..10, Vec::new()), [
            "hello",
            "hello world",
            "(hello world)",
            "Say (hello world).",
            "Say (hello world). Next sentence.",
            "blocks 0..1",
            // Both lines of the paragraph.
            "blocks 0..2",
            source,
        ]);
        // A list item, the items nested with it, their parent, the list.
        let source = "- 가\n  - 나\n  - 다\n- 라\n\n끝";
        let at = source.find('나').unwrap();
        assert_eq!(presses(source, at, at..at + 3, Vec::new()), [
            "나", "- 나", "blocks 1..2", "blocks 1..3", "blocks 0..3", "blocks 0..4", source,
        ]);
        // Blocks chosen with the mouse grow the same way.
        let source = "가\n나\n다\n\n라";
        assert_eq!(presses(source, 0, 0..0, vec![0, 2]), ["blocks 0..3", source]);
        assert_eq!(presses(source, 0, 0..0, vec![0, 1, 2, 4]), [source]);
        // A note of one block: its text is the note's text, which comes last.
        assert_eq!(presses("한 줄", 4, 4..7, Vec::new()), ["줄", "blocks 0..1", "한 줄"]);
        assert_eq!(presses("한 줄\n", 4, 4..7, Vec::new()), ["줄", "한 줄", "blocks 0..1", "한 줄\n"]);
        assert_eq!(presses("세포", 6, 0..6, Vec::new()), ["세포"]);
        // Nothing on an empty line, however often.
        let source = "앞 문단\n\n뒤 문단\n";
        for caret in [source.find("\n\n").unwrap() + 1, source.len()] {
            assert!(presses(source, caret, caret..caret, Vec::new()).is_empty());
        }
    }

    #[test]
    fn code_fences_keep_nested_pairs_and_inline_code_content() {
        for source in ["```rust\ncall(alpha, beta);\n```", "`call(alpha, beta)`"] {
            let start = source.find("alpha").unwrap();
            let next = expand(source, start..start + 5, start..start + 5).unwrap();
            assert_eq!(&source[next], "alpha, beta");
        }
        let source = "Use `two words` here";
        assert_eq!(expand(source, 5..8, 5..8), Some(5..14));
    }
}
