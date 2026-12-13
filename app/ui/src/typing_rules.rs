//! What a typed character becomes besides itself: a pair, a wrap around the
//! selection, a shorthand. Pure source rules; all offsets are UTF-8.
use std::ops::Range;

/// A line made of nothing but `*` or `_` and spaces: `***` on its way to a
/// rule, or to the start of bold text.
pub fn rule_marks_only(line: &str) -> bool {
    let line = line.trim_end_matches(['\r', '\n']);
    !line.trim().is_empty() && line.chars().all(|c| matches!(c, '*' | '_' | ' ' | '\t'))
}

/// The character that closes what `open` opens.
pub fn closer(open: &str) -> Option<&'static str> {
    Some(match open {
        "(" => ")",
        "[" => "]",
        "{" => "}",
        "\"" => "\"",
        _ => return None,
    })
}

/// The closer that comes with `open` typed at `caret`. Only where nothing
/// follows that the pair would swallow: before the end of the line, a space
/// or another closer. A quote that ends a word is the closing one already.
/// Markdown's own marks are never paired: an unfinished `**` would show and
/// vanish with every key.
pub fn paired(source: &str, caret: usize, open: &str) -> Option<&'static str> {
    let close = closer(open)?;
    let before = source.get(..caret)?.chars().next_back();
    let next = source[caret..].chars().next();
    // `](` begins the address of a link. With its closer it would be a
    // complete link at once, hidden before the address is typed.
    if before == Some('\\') || (open == "(" && before == Some(']')) {
        return None;
    }
    if !next.is_none_or(|c| c.is_whitespace() || ")]}:;,.!?".contains(c)) {
        return None;
    }
    if open == "\"" && before.is_some_and(|c| c.is_alphanumeric() || c == '"') {
        return None;
    }
    Some(close)
}

/// The marks a character typed over a selection puts around it instead of
/// replacing it. `inline` marks stay on one line.
pub fn wrapping(typed: &str) -> Option<(&'static str, &'static str, bool)> {
    Some(match typed {
        "*" => ("*", "*", true),
        "_" => ("_", "_", true),
        "`" => ("`", "`", true),
        "~" => ("~", "~", true),
        "(" => ("(", ")", false),
        "[" => ("[", "]", false),
        "{" => ("{", "}", false),
        "\"" => ("\"", "\"", false),
        "'" => ("'", "'", false),
        _ => return None,
    })
}

/// A Space after `[]`, `[ ]` or `[x]` where a line or a list item begins
/// makes it a task. Returns what to replace and with what; the caret goes to
/// the end of it.
pub fn typed_task(source: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let start = source.get(..caret)?.rfind('\n').map_or(0, |n| n + 1);
    let line = &source[start..caret];
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];
    let (bullet, boxed) = match rest.get(..2) {
        Some("- " | "* " | "+ ") => (&rest[..2], &rest[2..]),
        _ => ("- ", rest),
    };
    let state = match boxed {
        "[]" | "[ ]" => ' ',
        "[x]" | "[X]" => 'x',
        _ => return None,
    };
    // Typed as the list item already: `- [ ]` and its Space are Markdown.
    if rest.len() > boxed.len() && boxed.len() == 3 {
        return None;
    }
    Some((start + indent..caret, format!("{bullet}[{state}] ")))
}

/// The text between a pair of two-character marks that the mark typed at
/// `caret` closes: `**굵게*` and one more `*`. Both marks hug the text, and
/// neither is part of a longer run. Returns all of it and the text inside,
/// in the source as it is before the character is typed.
pub fn closed_by(source: &str, caret: usize, typed: &str) -> Option<(Range<usize>, Range<usize>)> {
    let mark = typed.chars().next().filter(|c| matches!(c, '*' | '~' | '=') && typed.len() == 1)?;
    let start = source.get(..caret)?.rfind('\n').map_or(0, |n| n + 1);
    let line = &source[start..caret];
    let body = line.strip_suffix(mark)?;
    if body.ends_with(mark) || source[caret..].starts_with(mark) {
        return None;
    }
    let pair = format!("{mark}{mark}");
    let open = body.rfind(&pair)?;
    let inner = &body[open + 2..];
    if inner.is_empty()
        || inner.contains(mark)
        || inner.starts_with(char::is_whitespace)
        || inner.ends_with(char::is_whitespace)
        || body[..open].ends_with(mark)
        || body[..open].ends_with('\\')
    {
        return None;
    }
    Some((start + open..caret, start + open + 2..start + open + 2 + inner.len()))
}

/// A web or mail address, all of the text and nothing else.
pub fn address(text: &str) -> Option<&str> {
    let text = text.trim();
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).or_else(|| text.strip_prefix("mailto:"))?;
    (!rest.is_empty() && !text.contains(char::is_whitespace) && !text.contains(['<', '>', '"'])).then_some(text)
}

/// Whether `word` begins with what is typed in the `/` menu so far.
///
/// The last character of `typed` may be a syllable an input method is still
/// composing. Typing 제목 goes through ㅈ, 제, 젬, 제모: the consonant that
/// begins the next syllable sits under the one before it for a moment. So
/// the last character matches a syllable of the word that has its first
/// consonant, or its consonant and vowel with the consonant under it being
/// the word's own or the one that begins the word's next syllable.
pub fn begins_with_typed(word: &str, typed: &str) -> bool {
    const FIRST: [char; 19] = ['ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];
    // The consonants under a syllable that are one consonant, as the first
    // consonant of a syllable: its place in `FIRST`.
    const UNDER: [(u32, usize); 14] = [(1, 0), (4, 2), (7, 3), (8, 5), (16, 6), (17, 7), (19, 9), (21, 11), (22, 12), (23, 14), (24, 15), (25, 16), (26, 17), (27, 18)];
    let parts = |c: char| ('가'..='힣').contains(&c).then(|| {
        let index = c as u32 - '가' as u32;
        ((index / 588) as usize, (index / 28) % 21, index % 28)
    });
    let word: Vec<char> = word.to_lowercase().chars().collect();
    let typed: Vec<char> = typed.to_lowercase().chars().collect();
    let Some((&last, before)) = typed.split_last() else { return true };
    if typed.len() > word.len() || word[..before.len()] != *before {
        return false;
    }
    let at = before.len();
    if word[at] == last {
        return true;
    }
    let Some((first, vowel, under)) = parts(word[at]) else { return false };
    if let Some(typed_first) = FIRST.iter().position(|c| *c == last) {
        return typed_first == first;
    }
    let Some((typed_first, typed_vowel, typed_under)) = parts(last) else { return false };
    if (typed_first, typed_vowel) != (first, vowel) {
        return false;
    }
    if typed_under == 0 {
        return true;
    }
    // The consonant under it begins the next syllable of the word.
    let next = word.get(at + 1).and_then(|c| parts(*c)).map(|(first, _, _)| first);
    under == 0 && UNDER.iter().any(|(code, begins)| *code == typed_under && Some(*begins) == next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_only_where_nothing_would_be_swallowed() {
        assert_eq!(paired("", 0, "("), Some(")"));
        assert_eq!(paired("앞 뒤", "앞".len(), "["), Some("]"));
        assert_eq!(paired("(", 1, "["), Some("]"));
        assert_eq!(paired("()", 1, "("), Some(")"));
        assert_eq!(paired("앞뒤", "앞".len(), "("), None, "text follows");
        assert_eq!(paired("\\", 1, "("), None, "escaped");
        assert_eq!(paired("[링크]", "[링크]".len(), "("), None, "the address of a link");
        assert_eq!(paired("그는 ", "그는 ".len(), "\""), Some("\""));
        assert_eq!(paired("그는 \"안녕", "그는 \"안녕".len(), "\""), None, "the quote that ends a word closes");
        assert_eq!(paired("", 0, "*"), None);
        assert_eq!(paired("", 0, "'"), None);
    }

    #[test]
    fn task_shorthand() {
        let task = |source: &str| typed_task(source, source.len()).map(|(range, text)| format!("{}{text}", &source[..range.start]));
        assert_eq!(task("[]").as_deref(), Some("- [ ] "));
        assert_eq!(task("[ ]").as_deref(), Some("- [ ] "));
        assert_eq!(task("[x]").as_deref(), Some("- [x] "));
        assert_eq!(task("- []").as_deref(), Some("- [ ] "));
        assert_eq!(task("앞\n  * []").as_deref(), Some("앞\n  * [ ] "));
        assert_eq!(task("- [ ]"), None, "already a task once the Space is typed");
        assert_eq!(task("글 []"), None);
        assert_eq!(task("[a]"), None);
        assert_eq!(task("> []"), None);
    }

    #[test]
    fn closing_marks() {
        let closed = |source: &str, typed: &str| closed_by(source, source.len(), typed).map(|(all, inner)| (source[all].to_string(), source[inner].to_string()));
        assert_eq!(closed("**중요(필수)*", "*"), Some(("**중요(필수)*".into(), "중요(필수)".into())));
        assert_eq!(closed("앞 ==형광=", "="), Some(("==형광=".into(), "형광".into())));
        assert_eq!(closed("~~취소~", "~"), Some(("~~취소~".into(), "취소".into())));
        assert_eq!(closed("**굵게 *", "*"), None, "the mark does not hug the text");
        assert_eq!(closed("** 굵게*", "*"), None);
        assert_eq!(closed("***굵게*", "*"), None, "a longer run");
        assert_eq!(closed("**굵게**", "*"), None);
        assert_eq!(closed("a == b =", "="), None);
        assert_eq!(closed("*기울임", "*"), None);
        assert_eq!(closed("\\**글*", "*"), None);
    }

    #[test]
    fn rule_lines_and_addresses() {
        assert!(rule_marks_only("***"));
        assert!(rule_marks_only(" _ _ _\n"));
        assert!(!rule_marks_only("   "));
        assert!(!rule_marks_only("***굵"));
        assert!(!rule_marks_only("---"));
        assert_eq!(address(" https://example.com/a?b=1 "), Some("https://example.com/a?b=1"));
        assert_eq!(address("mailto:a@example.com"), Some("mailto:a@example.com"));
        assert_eq!(address("https://"), None);
        assert_eq!(address("https://a b"), None);
        assert_eq!(address("example.com"), None);
        assert_eq!(address("주소 https://example.com"), None);
    }
    #[test]
    fn menu_words_while_composing() {
        for typed in ["", "ㅈ", "제", "젬", "제모", "제목"] {
            assert!(begins_with_typed("제목 1", typed), "{typed:?}");
        }
        for typed in ["ㅊ", "체", "쳌", "체크", "첵", "체킈"] {
            assert_eq!(begins_with_typed("체크리스트", typed), !["첵", "체킈"].contains(&typed), "{typed:?}");
        }
        assert!(begins_with_typed("Heading", "he"));
        assert!(begins_with_typed("code", "COD"));
        assert!(begins_with_typed("표", "ㅍ") && begins_with_typed("표", "표"));
        assert!(!begins_with_typed("표", "푠"), "nothing follows for the consonant to begin");
        assert!(!begins_with_typed("제목", "젝"));
        assert!(!begins_with_typed("제목", "ㅁ"));
        assert!(!begins_with_typed("제목", "제목들"));
        assert!(!begins_with_typed("code", "코"));
    }
}
