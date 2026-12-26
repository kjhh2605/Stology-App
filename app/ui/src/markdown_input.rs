//! Markdown source edits for native rich-editor keyboard commands.
//!
//! These are pure transformations: callers guard marked text/selection and apply
//! exactly one native replacement, keeping undo and the Markdown source intact.
use super::markdown_shortcuts::BlockLine;
use std::ops::Range;

/// The live editor already has these lines. Borrow them so looking up one
/// list item doesn't copy every label and range in the note.
fn with_lines<T>(source: &str, read: impl FnOnce(&[BlockLine]) -> T) -> T {
    if let Some(ast) = super::with_current_model(source, |model| model.ast()) {
        read(&ast.lines)
    } else {
        read(&super::block_lines(source))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Enter,
    ShiftEnter,
    Tab,
    BackTab,
    Backspace,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub replacement: String,
    /// Absolute UTF-8 byte offset in the resulting source.
    pub caret: usize,
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count()
}

/// The column where the text of a list item begins: behind `- ` or `12. `.
fn item_text_column(line: &str) -> Option<usize> {
    let prefix = list_or_quote_prefix(line).filter(|p| !p.quote)?;
    Some(leading_indent(line) + prefix.number.map_or(2, |digits| digits.len() + 2))
}

/// An item goes in under the item above it, to the column where that item's
/// text begins: two columns under a bullet, three under `1.`. With less under
/// a numbered item, a Markdown renderer reads no nesting. Going out, it lines
/// up with the item it was under.
fn item_shift(source: &str, start: usize, outdent: bool) -> isize {
    let indent = leading_indent(&source[start..]);
    let above = || source[..start].lines().rev().filter(|s| !s.trim().is_empty());
    if outdent {
        if indent == 0 {
            0
        } else if source[start..].starts_with('\t') {
            -1
        } else {
            let parent = above().find(|s| leading_indent(s) < indent && item_text_column(s).is_some());
            -((indent - parent.map_or(indent.saturating_sub(2), leading_indent)) as isize)
        }
    } else {
        match above().next().filter(|s| item_text_column(s).is_some()) {
            // Without an item above to go under, deeper indentation becomes literal code.
            None => {
                if indent == 0 {
                    2
                } else {
                    0
                }
            }
            Some(previous) if leading_indent(previous) < indent => 0,
            Some(_) => above()
                .find(|s| leading_indent(s) <= indent)
                .filter(|s| leading_indent(s) == indent)
                .and_then(item_text_column)
                .map_or(0, |column| (column - indent) as isize),
        }
    }
}

/// A blank line inside a nested block (especially code) belongs with its
/// surrounding lines. Leave it blank and keep looking for descendants.
fn item_indents(
    source: &str,
    start: usize,
    mut shift: isize,
) -> impl Iterator<Item = (usize, isize)> + '_ {
    let item = &source[start..];
    let indent = leading_indent(item);
    let content_column = || {
        let Some(column) = item_text_column(item) else { return indent + 1 };
        // Markdown allows one to four spaces after the marker. Five or
        // more leave the extra spaces for indented code inside the item.
        let extra = item[column..].bytes().take(4).take_while(|b| *b == b' ').count();
        column + if extra < 4 { extra } else { 0 }
    };
    let mut after_blank = false;
    let mut end = 0;
    for raw in item.split_inclusive('\n') {
        let blank = raw.trim().is_empty();
        if end > 0 && !blank {
            let leading = leading_indent(raw);
            let fence = opening(&raw[leading..]).is_some();
            // A fresh paragraph or fence belongs to the item only from
            // its text column. Never shift a separate opening fence alone.
            if leading <= indent || ((after_blank || fence) && leading < content_column()) {
                if fence && shift != 0 {
                    // Changing the parent can absorb even an untouched
                    // opener, leaving its body and closer outside the list.
                    let new_column = if shift > 0 {
                        indent + shift as usize
                    } else {
                        content_column().saturating_add_signed(shift)
                    };
                    let has_parent = || source[..start].lines().rev()
                        .find(|line| !line.trim().is_empty())
                        .is_some_and(|line| item_text_column(line).is_some());
                    if leading >= new_column && (shift < 0 || has_parent()) {
                        shift = 0;
                    }
                }
                break;
            }
        }
        after_blank = blank;
        end += raw.len();
    }
    item[..end]
        .split_inclusive('\n')
        .scan(start, move |offset, raw| {
            let at = *offset;
            *offset += raw.len();
            Some((at, if raw.trim().is_empty() { 0 } else { shift }))
        })
}

/// Apply the prefix changes as one undoable edit. Rebase both selection ends
/// over inserted spaces or the portion of a removed prefix preceding the end.
fn indent_edit(
    source: &str,
    selection: Range<usize>,
    changes: impl IntoIterator<Item = (usize, isize)>,
) -> super::markdown_shortcuts::Edit {
    let mut start = None;
    let mut end = selection.start;
    let mut replacement = String::new();
    let mut after = selection.clone();
    for (at, shift) in changes {
        if shift == 0 {
            continue;
        }
        if start.is_some() {
            replacement.push_str(&source[end..at]);
        }
        start.get_or_insert(at);
        let remove = (-shift).max(0) as usize;
        end = at + remove;
        if shift > 0 {
            replacement.extend(std::iter::repeat_n(' ', shift as usize));
        }
        let delta = |pos: usize| {
            if pos < at {
                0
            } else if shift > 0 {
                shift
            } else {
                -(remove.min(pos - at) as isize)
            }
        };
        after.start = after.start.saturating_add_signed(delta(selection.start));
        // A selection ending at the next line start excludes that line's prefix.
        if selection.is_empty() || selection.end != at || shift < 0 {
            after.end = after.end.saturating_add_signed(delta(selection.end));
        }
    }
    super::markdown_shortcuts::Edit {
        range: start.unwrap_or(end)..end,
        replacement,
        selection: after,
    }
}

fn indent_item(source: &str, start: usize, caret: usize, outdent: bool) -> Edit {
    let shift = item_shift(source, start, outdent);
    let edit = indent_edit(source, caret..caret, item_indents(source, start, shift));
    Edit {
        range: edit.range,
        replacement: edit.replacement,
        caret: edit.selection.start,
    }
}

/// Tab over a selection: every list item and code line the selection touches
/// moves one step, as one edit that keeps the same text selected. A selected
/// parent's children move with it, including children outside the selection,
/// exactly once. Other lines stay as they are.
pub fn indent_selected_lines(
    source: &str,
    selection: Range<usize>,
    outdent: bool,
) -> Option<super::markdown_shortcuts::Edit> {
    source.get(selection.clone())?;
    let mut changes: Vec<(usize, isize)> = Vec::new();
    with_lines(source, |lines| {
        let first = lines.partition_point(|block| block.bytes.end <= selection.start);
        let mut previous = None;
        for block in &lines[first..] {
            let at = block.bytes.start;
            if at >= selection.end {
                break;
            }
            if block.quote_depth != 0
                || !block.is_list
                || changes.last().is_some_and(|&(last, _)| at <= last)
            {
                continue;
            }
            // Selected siblings move together under the first one's parent.
            // In particular, one growing from 9. to 10. cannot push the
            // next sibling a column farther right. ⇧Tab finds the parent once.
            let indent = leading_indent(&source[at..]);
            let leading = &source[at..at + indent];
            let shift = match previous {
                Some((end, prefix, shift)) if at == end && leading == prefix => shift,
                _ => item_shift(source, at, outdent),
            };
            changes.extend(item_indents(source, at, shift));
            let last = changes.last().unwrap().0;
            let end = source[last..]
                .find('\n')
                .map_or(source.len(), |n| last + n + 1);
            previous = Some((end, leading, shift));
        }
    });
    // All three sequences are already in document order. Skip over the
    // earlier fences and the lines moved with a list parent only once.
    let mut code = fences(source).into_iter().peekable();
    let list_count = changes.len();
    let mut moved = 0;
    let mut offset = source[..selection.start].rfind('\n').map_or(0, |n| n + 1);
    for line in source[offset..].split_inclusive('\n') {
        let at = offset;
        offset += line.len();
        if at >= selection.end {
            break;
        }
        while code.peek().is_some_and(|block| block.bytes.end <= at) {
            code.next();
        }
        let Some(block) = code.peek() else { break };
        if at < block.body.start || block.closing.as_ref().is_some_and(|c| c.start <= at) {
            continue;
        }
        let content = line_without_ending(line);
        while moved < list_count && changes[moved].0 < at {
            moved += 1;
        }
        if content.is_empty() || (moved < list_count && changes[moved].0 == at) {
            continue;
        }
        // What the block puts in front of a line is not the code's.
        let own = block.lead(source, at).min(content.len());
        if content[own..].is_empty() {
            continue;
        }
        if !outdent {
            changes.push((at + own, 2));
        } else if content[own..].starts_with('\t') {
            changes.push((at + own, -1));
        } else {
            let spaces = content[own..].bytes().take_while(|b| *b == b' ').count().min(2);
            changes.push((at + own, -(spaces as isize)));
        }
    }
    if changes.is_empty() {
        return None;
    }
    changes.sort_by_key(|&(at, _)| at);
    let edit = indent_edit(source, selection, changes);
    Some(match settle_numbers(source, &edit.range, &edit.replacement) {
        Some(settled) => {
            let (range, replacement) = settled.edit(source);
            super::markdown_shortcuts::Edit {
                range,
                replacement,
                selection: settled.moved(edit.selection.start)..settled.moved(edit.selection.end),
            }
        }
        None => edit,
    })
}

/// A fenced code block as the parser reads it: the keys see the blocks the
/// note shows, also inside a list item or a quote.
#[derive(Debug)]
struct Fence {
    /// From the start of the opening line through the closing line, or as
    /// far as the code runs when nothing closes it.
    bytes: Range<usize>,
    /// Where the fence marks begin on the opening line.
    marks: usize,
    opening_end: usize,
    body: Range<usize>,
    closing: Option<Range<usize>>,
    marker: String,
    /// What a line starts with to belong to the block: the indentation of
    /// the opening fence, with the marks of a quote and the room of a list
    /// marker that stand in front of it.
    prefix: String,
}

impl Fence {
    /// How much of the line that starts at `line` is the block's, not code.
    fn lead(&self, source: &str, line: usize) -> usize {
        let text = &source[line..];
        if text.starts_with(self.prefix.as_str()) {
            self.prefix.len()
        } else if self.prefix.contains('>') {
            text.len() - uncontained(text, &self.prefix).len()
        } else {
            text.bytes().take_while(|b| *b == b' ').count().min(self.prefix.len())
        }
    }

    /// No code yet: at most the line that waits for it.
    fn is_empty(&self, source: &str) -> bool {
        let code = &source[self.body.clone()];
        code.is_empty() || code == self.prefix || code == self.prefix.trim_end()
    }
}

/// A line of a block without what its container puts in front of it.
fn uncontained<'a>(line: &'a str, prefix: &str) -> &'a str {
    if let Some(rest) = line.strip_prefix(prefix) {
        return rest;
    }
    // A quote mark may stand without its space.
    let lead = line.len() - line.trim_start_matches(['>', ' ', '\t']).len();
    match line[..lead].rfind('>') {
        Some(mark) if prefix.contains('>') => {
            let rest = &line[mark + 1..];
            rest.strip_prefix(' ').unwrap_or(rest)
        }
        _ => line,
    }
}

fn line_without_ending(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn opening(line: &str) -> Option<(&str, &str)> {
    let indent = line.bytes().take_while(|b| *b == b' ').count();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let first = *rest.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = rest.bytes().take_while(|b| *b == first).count();
    if count < 3 || (first == b'`' && rest[count..].contains('`')) {
        return None;
    }
    Some((&rest[..count], rest[count..].trim()))
}

fn is_closing(line: &str, marker: &str) -> bool {
    let indent = line.bytes().take_while(|b| *b == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &line[indent..];
    let count = rest
        .bytes()
        .take_while(|b| *b == marker.as_bytes()[0])
        .count();
    count >= marker.len() && rest[count..].trim().is_empty()
}

/// The parser emits code as text, leaving the closing marks outside the
/// final fragment. This works even when quote prefixes or list indentation
/// differ between the opening and closing lines. Skip the opening line
/// itself when the block has no text.
pub(super) fn has_closing_fence(source: &str, range: &Range<usize>, text_end: Option<usize>) -> bool {
    let tail = match text_end {
        Some(end) => &source[end..range.end],
        None => source[range.clone()].split_once('\n').map_or("", |(_, tail)| tail),
    };
    tail.contains(['`', '~'])
}

fn fences(source: &str) -> Vec<Fence> {
    super::parsed_fences(source, |range, _, text_end| {
        let start = source[..range.start].rfind('\n').map_or(0, |n| n + 1);
        let marks = range.start + source[range.start..range.end].bytes().take_while(|b| *b == b' ').count();
        let opening_text = line_without_ending(source[marks..].split('\n').next().unwrap_or(""));
        let (marker, _) = opening(opening_text)?;
        let opening_end = marks + opening_text.len();
        // The parser may stop short of the line break of the last line.
        let mut end = range.end.max(opening_end);
        if !source[..end].ends_with('\n') {
            end = source[end..].find('\n').map_or(source.len(), |n| end + n + 1);
        }
        let prefix: String = source[start..marks].chars().map(|c| if c == '>' || c == '\t' { c } else { ' ' }).collect();
        let body_start = source[opening_end..end].find('\n').map_or(end, |n| opening_end + n + 1);
        let closing = has_closing_fence(source, &range, text_end).then(|| {
            let written = start + line_without_ending(&source[start..end]).len();
            let last = source[..written].rfind('\n').map_or(0, |n| n + 1);
            last..end
        });
        // Nothing closes it and nothing follows: blank lines at the end
        // of the note are still its code.
        if closing.is_none() && source[end..].trim().is_empty() {
            end = source.len();
        }
        let mut body_end = closing.as_ref().map_or(end, |closing| closing.start);
        // The newline immediately before a closing fence is Markdown
        // structure, not the code block's editable final newline.
        if closing.is_some() && body_end > body_start && source[..body_end].ends_with('\n') {
            body_end -= 1;
            if source[..body_end].ends_with('\r') {
                body_end -= 1;
            }
        }
        Some(Fence {
            bytes: start..end,
            marks,
            opening_end,
            body: body_start.min(body_end)..body_end,
            closing,
            marker: marker.to_string(),
            prefix,
        })
    })
}

/// Place a picture after the complete code block, keeping the writer's
/// fence and its container intact. An unfinished block needs its closing
/// marker first. A selection of code stays intact, but selecting the entire
/// block, including its delimiters, still replaces it.
pub(super) fn picture_after_code(source: &str, selection: Range<usize>) -> Option<(usize, Option<String>)> {
    source.get(selection.clone())?;
    let block = fences(source).into_iter().find(|block| {
        if !selection.is_empty() {
            return block.body.start <= selection.start
                && selection.end <= block.closing.as_ref().map_or(block.bytes.end, |line| line.start);
        }
        let caret = selection.start;
        block.bytes.contains(&caret)
            || (caret == source.len()
                && caret == block.bytes.end
                && (block.closing.is_none() || !source.ends_with('\n')))
    })?;
    let closing = block
        .closing
        .is_none()
        .then(|| format!("{}{}", block.prefix, block.marker));
    Some((block.bytes.end, closing))
}

/// ⌘⌥0 in a code block: its lines are paragraphs again. The fence lines go
/// and the code stays as it is written; what a list item or a quote puts in
/// front of the block stays in front of its first line.
pub fn unfenced(source: &str, at: usize) -> Option<super::markdown_shortcuts::Edit> {
    let block = fences(source)
        .into_iter()
        .find(|block| block.bytes.start <= at && (at < block.bytes.end || at == source.len()))?;
    let head = &source[block.bytes.start..block.marks];
    let own = if block.body.is_empty() { 0 } else { block.lead(source, block.body.start).min(block.body.len()) };
    let code = &source[block.body.start + own..block.body.end];
    let ending = if source[..block.bytes.end].ends_with('\n') { newline(source) } else { "" };
    let caret = block.bytes.start + head.len() + code.len();
    Some(super::markdown_shortcuts::Edit {
        range: block.bytes.clone(),
        replacement: format!("{head}{code}{ending}"),
        selection: caret..caret,
    })
}

/// A fence typed by hand. Outside code, the third backtick gets its closing
/// fence at once, before the text below it can be read as code. Inside a
/// block that is closed already, the mark that would close it a second time
/// closes it there instead; see `close_here`.
pub fn typed_fence(source: &str, caret: usize, typed: &str) -> Option<Edit> {
    if !matches!(typed, "`" | "~") || caret > source.len() || !source.is_char_boundary(caret) { return None; }
    let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
    let end = start + line_without_ending(source[start..].split_inclusive('\n').next().unwrap_or("")).len();
    if caret > end {
        return None;
    }
    if let Some(block) = fences(source).iter().find(|block| block.body.start <= start && caret <= block.body.end) {
        let lead = block.lead(source, start);
        if block.closing.is_none() || caret < start + lead {
            return None;
        }
        let line = format!("{}{typed}{}", &source[start + lead..caret], &source[caret..end]);
        return is_closing(&line, &block.marker).then(|| close_here(source, block, start..end, lead));
    }
    if typed != "`" || &source[start..caret] != "``" || !source[caret..].starts_with(['\r', '\n']) {
        return None;
    }
    let ending = newline(source);
    Some(Edit { range: caret..caret, replacement: format!("`{ending}{ending}```"), caret: caret + 1 })
}

/// The writer typed the last mark of a closing fence on the line `typed`, in
/// a block that has its closing fence already. Left alone, the typed fence
/// would close the block and the old one would open a new block over all
/// that follows. So the block is closed here instead. On its last line the
/// typed marks go and the caret leaves below the block. Further up, the code
/// below gets an opening fence of its own and the caret a line in between.
/// `lead` is what the block puts in front of the typed line.
fn close_here(source: &str, block: &Fence, typed: Range<usize>, lead: usize) -> Edit {
    if typed.end == block.body.end {
        let from = if typed.start == block.body.start {
            typed.start + lead
        } else if source[..typed.start].ends_with("\r\n") {
            typed.start - 2
        } else {
            typed.start - 1
        };
        return exit_code(source, block, block.body.end - from, true);
    }
    let ending = newline(source);
    let (marker, prefix) = (&block.marker, &block.prefix);
    let named = &source[block.marks + marker.len()..block.opening_end];
    let head = format!("{marker}{ending}{}", prefix.trim_end());
    Edit {
        range: typed.start + lead..typed.end,
        caret: typed.start + lead + head.len(),
        replacement: format!("{head}{ending}{prefix}{marker}{named}"),
    }
}

fn language_id(value: &str) -> String {
    match value.to_ascii_lowercase().as_str() {
        "js" | "javascript" => "javascript".into(),
        "ts" | "typescript" => "typescript".into(),
        "py" | "python" => "python".into(),
        "rs" | "rust" => "rust".into(),
        "sh" | "shell" | "bash" => "bash".into(),
        "java" => "java".into(),
        "c#" | "cs" | "csharp" => "csharp".into(),
        "c++" | "cpp" => "cpp".into(),
        "plaintext" | "plain" | "txt" | "text" | "" => "text".into(),
        _ => value.into(),
    }
}

fn insert(caret: usize, value: &str) -> Edit {
    Edit {
        range: caret..caret,
        replacement: value.into(),
        caret: caret + value.len(),
    }
}

fn newline(source: &str) -> &'static str {
    if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn next_content(source: &str, start: usize) -> Option<usize> {
    let mut position = start;
    for line in source[start..].split_inclusive('\n') {
        if !line.trim().is_empty() {
            return Some(position);
        }
        position += line.len();
    }
    None
}

fn exit_code(source: &str, block: &Fence, trim: usize, force_new: bool) -> Edit {
    let remove_start = block.body.end - trim;
    let ending = newline(source);
    if let Some(closing) = &block.closing {
        if !force_new {
            if let Some(next) = next_content(source, closing.end) {
                return Edit {
                    range: remove_start..block.body.end,
                    replacement: String::new(),
                    caret: next - trim,
                };
            }
        }
        let mut replacement = source[block.body.end..block.bytes.end].to_string();
        if !replacement.ends_with('\n') {
            replacement.push_str(ending);
        }
        replacement.push_str(ending);
        let caret = remove_start + replacement.len();
        // When a next block exists, put a fresh empty paragraph before it.
        if force_new && block.bytes.end < source.len() {
            replacement.push_str(ending);
        }
        Edit {
            range: remove_start..block.bytes.end,
            replacement,
            caret,
        }
    } else {
        let replacement = format!("{ending}{}{}{ending}{ending}", block.prefix, block.marker);
        Edit {
            range: remove_start..block.body.end,
            caret: remove_start + replacement.len(),
            replacement,
        }
    }
}

/// The bytes two blank lines take at the end of code that ends with them.
/// In a quote, a line of nothing but the marks of the quote is blank.
fn blank_tail(content: &str, quoted: bool) -> Option<usize> {
    let blank: &[char] = if quoted { &[' ', '\t', '>'] } else { &[' ', '\t'] };
    let mut rest = content;
    for _ in 0..2 {
        rest = rest.trim_end_matches(blank).strip_suffix('\n')?;
        rest = rest.strip_suffix('\r').unwrap_or(rest);
    }
    Some(content.len() - rest.len())
}

struct Prefix {
    end: usize,
    next: String,
    quote: bool,
    /// Where the number of a numbered item stands in the line.
    number: Option<Range<usize>>,
}
fn list_or_quote_prefix(line: &str) -> Option<Prefix> {
    let indent = line
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    let rest = &line[indent..];
    let mut length;
    let mut next;
    let mut quote = false;
    let mut number = None;
    if rest.starts_with('>') && matches!(rest.as_bytes().get(1), Some(b' ' | b'\t')) {
        length = 2;
        while rest[length..].starts_with("> ") {
            length += 2;
        }
        next = rest[..length].to_string();
        quote = true;
    } else if matches!(rest.as_bytes().first(), Some(b'-' | b'+' | b'*'))
        && matches!(rest.as_bytes().get(1), Some(b' ' | b'\t'))
    {
        length = 2;
        next = rest[..length].to_string();
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0
            || digits > 9
            || !matches!(rest.as_bytes().get(digits), Some(b'.' | b')'))
            || !matches!(rest.as_bytes().get(digits + 1), Some(b' ' | b'\t'))
        {
            return None;
        }
        let value: u64 = rest[..digits].parse().ok()?;
        length = digits + 2;
        next = format!("{}{} ", value + 1, rest.as_bytes()[digits] as char);
        number = Some(indent..indent + digits);
    }
    while matches!(rest.as_bytes().get(length), Some(b' ' | b'\t')) {
        length += 1;
    }
    if rest[length..].starts_with("[ ] ")
        || rest[length..].starts_with("[x] ")
        || rest[length..].starts_with("[X] ")
    {
        length += 4;
        next.push_str("[ ] ");
    }
    Some(Prefix {
        end: indent + length,
        next: format!("{}{next}", &line[..indent]),
        quote,
        number,
    })
}

/// Resolve the structural newlines emitted by block insertion along with the
/// block. Additional blank paragraphs belong to the writer.
fn preceding_block(source: &str, caret: usize) -> Option<Range<usize>> {
    use pulldown_cmark::{CodeBlockKind, Event, Tag};
    // A rule is deleted whole from the line below it, or from its own end
    // when it is the last line.
    if let Some(rule) = super::rules_cached(source).into_iter().find(|rule| rule.end == caret) {
        return Some(rule);
    }
    let check_table = |range: &Range<usize>| -> bool {
        let Some(gap) = source.get(range.end..caret) else { return false };
        gap.is_empty() || super::table_separator(source, range.end).is_some_and(|r| r.end == caret)
    };
    let check_fence = |range: &Range<usize>| -> bool {
        let Some(gap) = source.get(range.end..caret) else { return false };
        let raw = &source[range.clone()];
        let Some((first, rest)) = raw.split_once('\n') else { return false };
        let Some((marker, _)) = opening(first) else { return false };
        rest.lines().last().is_some_and(|last| is_closing(last, marker))
            && (gap.is_empty() || (!raw.ends_with('\n') && matches!(gap, "\n" | "\r\n")))
    };
    let check_image = |range: &Range<usize>, dest_url: &str| -> bool {
        if !super::image_edit::is_diagram_link(dest_url) {
            return false;
        }
        let Some(gap) = source.get(range.end..caret) else { return false };
        gap.is_empty() || (source[..range.start].rsplit('\n').next().unwrap_or("").trim().is_empty()
            && matches!(gap, "\n" | "\r\n" | "\n\n" | "\r\n\r\n"))
    };
    if let Some(found) = super::try_preceding_block_cached(source, caret, &check_table, &check_fence, &check_image) {
        return found;
    }
    for (event, range) in super::parse(source).into_offset_iter() {
        let adjacent = match event {
            Event::Start(Tag::Table(_)) => check_table(&range),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))) => check_fence(&range),
            Event::Start(Tag::Image { dest_url, .. }) => check_image(&range, &dest_url),
            _ => false,
        };
        if adjacent { return Some(range.start..caret); }
    }
    None
}

/// The numbers of the lists an edit touched, put right in the text it leaves.
struct Renumbered {
    result: String,
    /// Every number rewritten: where, how long it was and how long it is, in
    /// the order the rewrites were made.
    rewrites: Vec<(usize, usize, usize)>,
}
impl Renumbered {
    /// Where an offset of the text right after the edit is now.
    fn moved(&self, offset: usize) -> usize {
        moved_by(&self.rewrites, offset)
    }
    /// The edit and the rewrites as one replacement in `source`.
    fn edit(&self, source: &str) -> (Range<usize>, String) {
        let result = self.result.as_str();
        let mut prefix = source.bytes().zip(result.bytes()).take_while(|(a, b)| a == b).count();
        while !source.is_char_boundary(prefix) {
            prefix -= 1;
        }
        let most = source.len().min(result.len()) - prefix;
        let mut suffix = source.bytes().rev().zip(result.bytes().rev()).take_while(|(a, b)| a == b).count().min(most);
        while !source.is_char_boundary(source.len() - suffix) {
            suffix -= 1;
        }
        (prefix..source.len() - suffix, result[prefix..result.len() - suffix].to_string())
    }
}
fn moved_by(rewrites: &[(usize, usize, usize)], mut offset: usize) -> usize {
    for &(at, old, new) in rewrites {
        if offset >= at + old {
            offset = offset + new - old;
        } else if offset > at {
            offset = at + new.min(offset - at);
        }
    }
    offset
}

/// The digits of the numbered line that starts at `line`.
fn numbered_at(text: &str, line: usize) -> Option<Range<usize>> {
    if line > text.len() || (line > 0 && text.as_bytes()[line - 1] != b'\n') {
        return None;
    }
    let start = line + leading_indent(&text[line..]);
    let rest = &text.as_bytes()[start..];
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    ((1..=9).contains(&digits)
        && matches!(rest.get(digits), Some(b'.' | b')'))
        && matches!(rest.get(digits + 1), Some(b' ' | b'\t')))
    .then_some(start..start + digits)
}

/// When `9.` becomes `10.`, the item's content moves one column. Its
/// descendants must follow, or Markdown reads them as siblings (and a
/// following code fence can detach from the list entirely).
fn align_numbered_children(
    result: &mut String,
    rewrites: &mut Vec<(usize, usize, usize)>,
    block: &BlockLine,
    digits: &Range<usize>,
    width: usize,
) {
    if digits.len() == width {
        return;
    }
    let old = digits.end + 2 - block.bytes.start;
    let new = old - digits.len() + width;
    let start = block.bytes.end;
    let mut end = start;
    let mut shifted = String::new();
    for raw in result[start..].split_inclusive('\n') {
        if raw.trim().is_empty() {
            shifted.push_str(raw);
        } else if raw.bytes().take_while(|b| *b == b' ').count() >= old {
            rewrites.push((start + shifted.len(), old, new));
            shifted.extend(std::iter::repeat_n(' ', new));
            shifted.push_str(&raw[old..]);
        } else {
            break;
        }
        end += raw.len();
    }
    if end > start {
        result.replace_range(start..end, &shifted);
    }
}

/// A numbered list starts with `1.` and counts on from there. An edit that
/// moves an item under another, or takes the first item off a list, leaves
/// numbered lines that begin no list: each one that was an item before starts
/// its list anew. The lists the edit touched then carry in the source the
/// numbers they show.
fn settle_numbers(source: &str, range: &Range<usize>, replacement: &str) -> Option<Renumbered> {
    use super::markdown_shortcuts::blocks;
    if range.is_empty() && replacement.is_empty() {
        return None;
    }
    // The commands that call this only continue or rearrange existing
    // items. Without a numbered item there is nothing to renumber. In
    // particular, typing in bullets, tasks or code needs no second parse.
    if !source.contains(". ") && !source.contains(") ") {
        return None;
    }
    let delta = replacement.len() as isize - range.len() as isize;
    let lines: Vec<usize> = with_lines(source, |lines| {
        lines
            .iter()
            .filter(|block| block.ordinal.is_some())
            .filter_map(|block| {
                let at = block.bytes.start;
                if at <= range.start {
                    Some(at)
                } else if at >= range.end {
                    Some(at.saturating_add_signed(delta))
                } else {
                    None
                }
            })
            .collect()
    });
    if lines.is_empty() {
        return None;
    }
    let mut result = source.to_string();
    result.replace_range(range.clone(), replacement);
    let mut after = blocks(&result);
    let mut rewrites: Vec<(usize, usize, usize)> = Vec::new();
    // Work forward through the old lines exactly once. A newly orphaned
    // item can restart its list, so the ones below it need a fresh lookup.
    let mut removed = 0;
    for at in lines {
        let at = at - removed;
        let line = result[..at].rfind('\n').map_or(0, |n| n + 1);
        if !result[line..at].bytes().all(|b| matches!(b, b' ' | b'\t')) {
            continue;
        }
        if after
            .binary_search_by_key(&line, |block| block.bytes.start)
            .is_ok_and(|i| after[i].ordinal.is_some())
        {
            continue;
        }
        let Some(digits) = numbered_at(&result, line) else {
            continue;
        };
        if &result[digits.clone()] == "1" {
            continue;
        }
        let mut trial = result.clone();
        trial.replace_range(digits.clone(), "1");
        let found = blocks(&trial);
        if found
            .binary_search_by_key(&line, |block| block.bytes.start)
            .is_ok_and(|i| found[i].ordinal.is_some())
        {
            removed += digits.len() - 1;
            rewrites.push((digits.start, digits.len(), 1));
            result = trial;
            after = found;
        }
    }
    let line_start = |at: usize| result[..at].rfind('\n').map_or(0, |n| n + 1);
    let first = line_start(line_start(moved_by(&rewrites, range.start)).saturating_sub(1));
    let changed = moved_by(&rewrites, range.start + replacement.len()).min(result.len());
    let line_end = |at: usize| result[at..].find('\n').map_or(result.len(), |n| at + n);
    let last = line_end((line_end(changed) + 1).min(result.len()));
    let touched: std::collections::HashSet<usize> = after
        .iter()
        .filter(|block| block.bytes.start <= last && first < block.bytes.end)
        .filter_map(|block| block.list)
        .collect();
    for block in after.iter().rev().filter(|block| block.list.is_some_and(|list| touched.contains(&list))) {
        let (Some(digits), Some(ordinal)) = (numbered_at(&result, block.bytes.start), block.ordinal) else {
            continue;
        };
        let written = ordinal.to_string();
        if result[digits.clone()] != written {
            align_numbered_children(&mut result, &mut rewrites, block, &digits, written.len());
            rewrites.push((digits.start, digits.len(), written.len()));
            result.replace_range(digits, &written);
        }
    }
    (!rewrites.is_empty()).then_some(Renumbered { result, rewrites })
}

/// Return one source edit for a collapsed selection, or let native text editing
/// handle the command. Invalid offsets are rejected instead of panicking.
pub fn command(source: &str, caret: usize, command: Command) -> Option<Edit> {
    let edit = key_edit(source, caret, command)?;
    Some(match settle_numbers(source, &edit.range, &edit.replacement) {
        Some(settled) => {
            let (range, replacement) = settled.edit(source);
            Edit { range, replacement, caret: settled.moved(edit.caret) }
        }
        None => edit,
    })
}

/// Enter in the text of a quote line, which ends at `written`: the quote
/// ends, and what follows the caret is a paragraph on the next row.
///
/// In the source a blank line parts the two, as Markdown has it: without
/// one the paragraph would be read as more of the quote. The note does not
/// show that line (see `markdown_shortcuts::quote_gaps`), so the caret goes
/// one row down, to the line after it. Where the quote ends the note the
/// blank line itself is that row (see `markdown_shortcuts::quote_tail`).
fn quote_end(source: &str, caret: usize, written: usize, ending: &str) -> Edit {
    let insert = |text: String, before: usize| Edit { range: caret..caret, caret: caret + before, replacement: text };
    if caret < written {
        return insert(format!("{ending}{ending}"), 2 * ending.len());
    }
    let rest = &source[written..];
    if rest.is_empty() {
        return insert(format!("{ending}{ending}"), ending.len());
    }
    let below = written + if rest.starts_with("\r\n") { 2 } else { 1 };
    let blank = source[below..].split_inclusive('\n').next().filter(|line| line.ends_with('\n') && line.trim().is_empty());
    // A blank line that is there already ends the quote: the new row goes
    // below it. So it does below the quote's own line break at the end of
    // the note.
    let at = match blank {
        Some(line) => below + line.len(),
        None if below == source.len() => below,
        None => return insert(format!("{ending}{ending}"), 2 * ending.len()),
    };
    Edit { range: at..at, replacement: ending.into(), caret: at }
}

fn key_edit(source: &str, caret: usize, command: Command) -> Option<Edit> {
    if caret > source.len() || !source.is_char_boundary(caret) {
        return None;
    }
    if command == Command::Backspace {
        if let Some(range) = preceding_block(source, caret) {
            return Some(Edit { caret: range.start, range, replacement: String::new() });
        }
    }
    let ending = newline(source);
    for block in fences(source) {
        let prefix = block.prefix.as_str();
        // The fence becomes a code block only once Enter commits the shortcut.
        if command == Command::Enter && caret == block.opening_end {
            match &block.closing {
                // The block the third backtick made: on to its empty line.
                Some(closing) if block.is_empty(source) && closing.start > block.body.start => {
                    return Some(Edit { range: caret..caret, replacement: String::new(), caret: block.body.end });
                }
                Some(_) => {}
                None => {
                    let (marker, language) = opening(&source[block.marks..block.opening_end])?;
                    let head = format!("{marker}{}{ending}{prefix}", language_id(language));
                    return Some(Edit {
                        range: block.marks..block.opening_end,
                        caret: block.marks + head.len(),
                        replacement: format!("{head}{ending}{prefix}{marker}"),
                    });
                }
            }
        }
        // Backspace right behind the marks of an opening fence.
        if command == Command::Backspace && caret == block.opening_end && caret == block.marks + block.marker.len() {
            return Some(match &block.closing {
                // The block the third backtick made, still empty: back to
                // the two marks typed before it. One mark less alone would
                // leave the closing fence to open a block over all below.
                Some(_) if block.is_empty(source) => Edit {
                    range: block.marks..block.bytes.end,
                    replacement: format!("{}{}", &block.marker[..block.marker.len() - 1], if source[..block.bytes.end].ends_with('\n') { ending } else { "" }),
                    caret: caret - 1,
                },
                Some(_) => Edit { range: caret..caret, replacement: String::new(), caret },
                // Nothing closes it: without the mark it is text again.
                None => Edit { range: caret - 1..caret, replacement: String::new(), caret: caret - 1 },
            });
        }
        if block.body.start <= caret && caret <= block.body.end {
            let line = source[..caret].rfind('\n').map_or(0, |n| n + 1).max(block.body.start);
            // Where the code of the caret's line begins, behind what the
            // block puts in front of every line.
            let code = line + block.lead(source, line);
            return match command {
                // Take one step of indentation off the code of the line.
                Command::BackTab => {
                    let remove = if source[code..].starts_with('\t') {
                        1
                    } else {
                        source[code..].bytes().take_while(|b| *b == b' ').count().min(2)
                    };
                    Some(Edit {
                        range: code..code + remove,
                        replacement: String::new(),
                        caret: if caret <= code { caret } else { (caret - remove).max(code) },
                    })
                }
                Command::Tab => {
                    if block
                        .closing
                        .as_ref()
                        .is_some_and(|c| c.start == block.body.start)
                    {
                        // Imported empty fences may have no intervening body
                        // line. Keep the closing fence on its own line.
                        let mut edit = insert(caret, &format!("{prefix}  {ending}"));
                        edit.caret = caret + prefix.len() + 2;
                        Some(edit)
                    } else {
                        Some(insert(caret, "  "))
                    }
                }
                Command::ShiftEnter => Some(exit_code(source, &block, 0, true)),
                // A new line of code starts with what keeps it in the block.
                // Enter after two blank lines at the end of the code leaves.
                Command::Enter => match blank_tail(&source[block.body.clone()], prefix.contains('>')).filter(|_| caret == block.body.end) {
                    Some(blank) => Some(exit_code(source, &block, blank, false)),
                    None => Some(insert(caret, &format!("{ending}{prefix}"))),
                },
                Command::Backspace if caret > code => None,
                // Where the block puts something in front of its lines, one
                // character less of that would put the line outside the
                // block. The line joins the one above, as it does elsewhere.
                Command::Backspace if line > block.body.start => (code > line).then(|| {
                    let above = line - if source[..line].ends_with("\r\n") { 2 } else { 1 };
                    Edit { range: above..code, replacement: String::new(), caret: above }
                }),
                // Empty code block -> paragraph, with a single undoable edit.
                // A list marker or a quote mark before the fence stays.
                Command::Backspace if block.is_empty(source) => {
                    let from = if source[block.bytes.start..block.marks].trim().is_empty() { block.bytes.start } else { block.marks };
                    Some(Edit { range: from..block.bytes.end, replacement: String::new(), caret: from })
                }
                // The opening newline is structure. Deleting it would
                // concatenate the first code token into the language ID.
                Command::Backspace => Some(Edit { range: caret..caret, replacement: String::new(), caret }),
            };
        }
        // Never interpret code text as list or quote syntax, including fences.
        if block.bytes.start <= caret && caret < block.bytes.end {
            return None;
        }
    }
    let start = source[..caret].rfind('\n').map(|n| n + 1).unwrap_or(0);
    let end = source[caret..]
        .find('\n')
        .map(|n| caret + n)
        .unwrap_or(source.len());
    let line = line_without_ending(&source[start..end]);
    if command == Command::Enter {
        let indent = line.bytes().take_while(|b| *b == b' ').count();
        let hashes = line[indent..].bytes().take_while(|b| *b == b'#').count();
        let hash_end = indent + hashes;
        if indent <= 3
            && (1..=6).contains(&hashes)
            && matches!(line.as_bytes().get(hash_end), Some(b' ' | b'\t'))
        {
            let spaces = line[hash_end..]
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            let prefix_end = hash_end + spaces;
            if caret == start + prefix_end && prefix_end < line.len() {
                return Some(Edit {
                    range: start..start,
                    replacement: ending.into(),
                    caret: caret + ending.len(),
                });
            }
        }
    }
    let mut prefix = list_or_quote_prefix(line)?;
    if caret < start + prefix.end {
        return None;
    }
    let indent = leading_indent(line);
    // Only continue markers that are part of the rendered note. A date is
    // plain text, and a deeply indented example may be literal code.
    if prefix.number.is_some() || indent >= 4 || line[..indent].contains('\t') {
        let ordinal = with_lines(source, |lines| {
            let i = lines
                .binary_search_by_key(&start, |block| block.bytes.start)
                .ok()?;
            Some(lines[i].ordinal)
        })?;
        if let Some(digits) = prefix.number.clone() {
            let written = (line[digits.clone()].parse::<u64>().ok()? + 1).to_string();
            prefix.next.replace_range(
                digits.start..digits.start + written.len(),
                &(ordinal? + 1).to_string(),
            );
        }
    }
    if !prefix.quote && matches!(command, Command::Tab | Command::BackTab) {
        return Some(indent_item(
            source,
            start,
            caret,
            command == Command::BackTab,
        ));
    }
    if command == Command::Enter
        && !prefix.quote
        && indent > 0
        && line[prefix.end..].trim().is_empty()
    {
        return Some(indent_item(source, start, caret, true));
    }
    match command {
        Command::Backspace if caret == start + prefix.end => Some(Edit {
            range: start..start + prefix.end,
            replacement: String::new(),
            caret: start,
        }),
        Command::Enter if line[prefix.end..].trim().is_empty() => {
            // The line stops being a quote line in place. Under another
            // quote line it becomes the blank line that ends that quote,
            // and the caret goes to the line after it, if there is one.
            let above = source[..start].strip_suffix('\n').map(|head| head.strip_suffix('\r').unwrap_or(head));
            let under_quote = prefix.quote
                && above.is_some_and(|head| list_or_quote_prefix(head.rsplit('\n').next().unwrap_or("")).is_some_and(|above| above.quote));
            let written = start + line.len();
            let rest = &source[written..];
            let own_break = if rest.starts_with("\r\n") { 2 } else { rest.len().min(1) };
            // The blank line this line had under it is that line after it.
            let blank_below = own_break > 0
                && rest[own_break..].split_inclusive('\n').next().is_some_and(|next| next.ends_with('\n') && next.trim().is_empty());
            let (ended, below) = match under_quote {
                true if blank_below => ("", own_break),
                true if rest.is_empty() => (ending, 0),
                true => (ending, ending.len()),
                false => ("", 0),
            };
            Some(Edit { range: start..written, replacement: ended.into(), caret: start + below })
        }
        Command::Enter if prefix.quote => Some(quote_end(source, caret, start + line.len(), ending)),
        Command::ShiftEnter if prefix.quote => {
            Some(insert(caret, &format!("{ending}{}", prefix.next)))
        }
        // Splitting before the first character adds a blank task *above*
        // the text. Keep the check next to the work that was completed.
        Command::Enter
            if caret == start + prefix.end
                && (line[..prefix.end].ends_with("[x] ")
                    || line[..prefix.end].ends_with("[X] ")) =>
        {
            let replacement = format!("{}[ ] {ending}", &line[..prefix.end - 4]);
            Some(Edit {
                range: start..start,
                caret: caret + replacement.len(),
                replacement,
            })
        }
        Command::Enter => Some(insert(caret, &format!("{ending}{}", prefix.next))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backspace_after_table_deletes_only_the_table() {
        for ending in ["\n", "\r\n"] {
            let table = format!("| 이름 | 값 |{ending}| --- | --- |{ending}| 한글 | 😀 |{ending}");
            let source = format!("앞{ending}{ending}{table}{ending}뒤");
            let caret = source.find("뒤").unwrap() - ending.len();
            let (result, after) = apply(&source, caret, Command::Backspace);
            assert_eq!(result, format!("앞{ending}{ending}{ending}뒤"));
            assert_eq!(after, format!("앞{ending}{ending}").len());
            assert!(command(&source, source.len(), Command::Backspace).is_none());
        }
        let table = "| A | B |\n| - | - |\n| 1 | 2 |";
        assert_eq!(apply(table, table.len(), Command::Backspace), (String::new(), 0));
        let code = "```\n| A | B |\n| - | - |\n```\n";
        assert_eq!(apply(code, code.len(), Command::Backspace), (String::new(), 0));
    }
    #[test]
    fn backspace_after_rule_deletes_the_whole_rule() {
        for ending in ["\n", "\r\n"] {
            for (before, after) in [("본문", "뒤"), ("본문", ""), ("본문{e}", "뒤"), ("- 항목", "{e}뒤"), ("", "뒤")] {
                let (before, after) = (before.replace("{e}", ending), after.replace("{e}", ending));
                let head = if before.is_empty() { String::new() } else { format!("{before}{ending}") };
                let source = format!("{head}---{ending}{after}");
                assert_eq!(apply(&source, head.len() + 3 + ending.len(), Command::Backspace),
                    (format!("{head}{after}"), head.len()), "{source:?}");
            }
        }
        assert_eq!(apply("앞\n\n***", 8, Command::Backspace), ("앞\n\n".into(), 5));
        // Not rules: unfinished marks, code, and a caret further down.
        for (source, caret) in [("본문\n--\n", 10), ("```\n---\n", 8), ("---\n\n", 5), ("본문\n===\n", 11)] {
            assert!(command(source, caret, Command::Backspace).is_none(), "{source:?}");
        }
    }
    #[test]
    fn backspace_at_attachment_boundaries() {
        let link = "![회로](<../.diagram/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.svg>)";
        for ending in ["\n", "\r\n"] {
            for block in [format!("{link}{ending}{ending}"), format!("~~~rs{ending}😀{ending}~~~{ending}"),
                format!("| 열 |{ending}| --- |{ending}| 값 |{ending}{ending}")] {
                let prefix = format!("앞{ending}{ending}");
                let source = format!("{prefix}{block}뒤");
                assert_eq!(apply(&source, prefix.len()+block.len(), Command::Backspace),
                    (format!("{prefix}뒤"), prefix.len()));
            }
        }
        for text in [format!("`{link}`"), format!("    {link}"), "~~~rs\n미완성".into(),
            "![이미지](pic.png)\n".into(), format!("{link}\n\n\n")] {
            assert!(command(&text, text.len(), Command::Backspace).is_none());
        }
    }
    #[test]
    fn continue_numbering_below_two_space_bullets() {
        for ending in ["\n", "\r\n"] {
            let note = ["1. 지난 학기", "  - [x] 한국사", "  - [ ] 국어", "2. 이번 학기"].join(ending);
            let (next, caret) = apply(&note, note.len(), Command::Enter);
            assert_eq!(next, format!("{note}{ending}3. "));
            assert_eq!(caret, next.len());
        }
    }
    #[test]
    fn bullet_tab_enter_outdent_exit_sequence() {
        for marker in ["-", "*", "+"] {
            let source = format!("{marker} 부모\n{marker} 자식 😀");
            let (nested, caret) = apply(&source, source.len(), Command::Tab);
            assert_eq!(nested, format!("{marker} 부모\n  {marker} 자식 😀"));
            let (empty, caret) = apply(&nested, caret, Command::Enter);
            assert_eq!(empty, format!("{nested}\n  {marker} "));
            let (parent, caret) = apply(&empty, caret, Command::Enter);
            assert_eq!(parent, format!("{nested}\n{marker} "));
            let (plain, caret) = apply(&parent, caret, Command::Enter);
            assert_eq!(plain, format!("{nested}\n"));
            assert_eq!(caret, plain.len());
        }
    }
    #[test]
    fn bullet_indent_moves_children_and_preserves_midline_caret() {
        let source = "- 부모\r\n- 자식 😀\r\n  - 하위\r\n- 다음";
        let caret = source.find('😀').unwrap();
        let (nested, after) = apply(source, caret, Command::Tab);
        assert_eq!(nested, "- 부모\r\n  - 자식 😀\r\n    - 하위\r\n- 다음");
        assert_eq!(&nested[after..after + 4], "😀");
        let (restored, after) = apply(&nested, after, Command::BackTab);
        assert_eq!(restored, source);
        assert_eq!(after, caret);
        assert_eq!(apply("- ", 2, Command::BackTab), ("- ".into(), 2));
        let (first, caret) = apply("- ", 2, Command::Tab);
        assert_eq!(first, "  - ");
        assert_eq!(apply(&first, caret, Command::Tab), (first, caret));
        assert_eq!(apply("```\n- code\n```", 10, Command::BackTab), ("```\n- code\n```".into(), 10));
        assert_eq!(apply("```\n    code\n```", 12, Command::BackTab), ("```\n  code\n```".into(), 10));
        assert_eq!(apply("```\n\tcode\n```", 5, Command::BackTab), ("```\ncode\n```".into(), 4));
        assert!(command("    - literal", 13, Command::Tab).is_none());
    }
    #[test]
    fn numbered_tab_preserves_partial_selection_and_moves_each_item_once() {
        for newline in ["\n", "\r\n"] {
            let source = ["1. 부모", "2. 앞 한글😀 뒤", "   - 하위", "3) 마지막", "4. 다음"].join(newline);
            let range = source.find("한글").unwrap()..source.find("4.").unwrap();
            let edit = indent_selected_lines(&source, range.clone(), false).unwrap();
            let mut result = source.clone();
            result.replace_range(edit.range, &edit.replacement);
            // Under `1.` the text begins three columns in, and the items
            // that went in are a list of their own, counted from one.
            assert_eq!(result, ["1. 부모", "   1. 앞 한글😀 뒤", "      - 하위", "   2) 마지막", "2. 다음"].join(newline));
            assert_eq!(edit.selection, result.find("한글").unwrap()..result.find("2. 다음").unwrap());
            let edit = indent_selected_lines(&result, edit.selection, true).unwrap();
            result.replace_range(edit.range, &edit.replacement);
            assert_eq!((result, edit.selection), (source, range));
        }
    }

    #[test]
    fn numbered_tab_keeps_text_selected_at_indent_limit_and_skips_literal_code() {
        let source = "  1. 앞😀뒤\n     - 하위";
        let start = source.find('😀').unwrap();
        let selection = start..start + '😀'.len_utf8();
        let edit = indent_selected_lines(source, selection.clone(), false).unwrap();
        assert!(edit.range.is_empty() && edit.replacement.is_empty());
        assert_eq!(edit.selection, selection);
        let edit = indent_selected_lines(source, selection, true).unwrap();
        let mut result = source.to_owned();
        result.replace_range(edit.range, &edit.replacement);
        assert_eq!(result, "1. 앞😀뒤\n   - 하위");
        assert_eq!(&result[edit.selection], "😀");
        for source in ["    1. 예시", "일반 문단\n둘째 문단", "# 제목", "> 인용"] {
            assert!(indent_selected_lines(source, 0..source.len(), false).is_none());
        }
    }

    #[test]
    fn selected_siblings_align_even_when_the_number_grows() {
        let head = (1..=9)
            .map(|n| format!("{n}. 항목"))
            .collect::<Vec<_>>()
            .join("\n");
        let source = format!("{head}\n10. 열\n11. 열하나\n12. 다음");
        let range = source.find('열').unwrap()..source.find("12.").unwrap();
        let edit = indent_selected_lines(&source, range.clone(), false).unwrap();
        let mut result = source.clone();
        result.replace_range(edit.range, &edit.replacement);
        assert_eq!(result, format!("{head}\n   1. 열\n   2. 열하나\n10. 다음"));
        assert_eq!(&result[edit.selection.clone()], "열\n   2. 열하나\n");
        let edit = indent_selected_lines(&result, edit.selection, true).unwrap();
        result.replace_range(edit.range, &edit.replacement);
        assert_eq!(result, source);
        assert_eq!(edit.selection, range);
    }

    #[test]
    fn indenting_a_parent_keeps_code_together_across_blank_lines() {
        for (source, expected) in [
            (
                "- 앞\n- 항목\n  ```\n  한글\n\n  코드\n  ```\n- 뒤",
                "- 앞\n  - 항목\n    ```\n    한글\n\n    코드\n    ```\n- 뒤",
            ),
            (
                "1. 앞\n2. 항목\n\n   ~~~\n   코드\n   ~~~\n끝",
                "1. 앞\n   1. 항목\n\n      ~~~\n      코드\n      ~~~\n끝",
            ),
        ] {
            let caret = source.find("항목").unwrap();
            let (result, after) = apply(source, caret, Command::Tab);
            assert_eq!(result, expected);
            assert_eq!(apply(&result, after, Command::BackTab), (source.to_string(), caret));
        }
    }

    #[test]
    fn indenting_an_item_leaves_separate_blocks_at_their_own_columns() {
        for ending in ["\n", "\r\n"] {
            for (head, moved, tail) in [
                ("1. 위\n2. 항목", "1. 위\n   1. 항목", "\n\n  ```rust\nfn main(){}\n```\n끝"),
                ("1. 위\n2. 항목", "1. 위\n   1. 항목", "\n  ~~~\n예시\n~~~\n끝"),
                ("1. 항목", "  1. 항목", "\n\n  ```\n코드\n```\n끝"),
                ("1. 위\n-  항목", "1. 위\n   -  항목", "\n\n  ```\n코드\n```\n끝"),
                ("- 위\n- 항목", "- 위\n  - 항목", "\n \n\n 독립 문단\n끝"),
            ] {
                let source = format!("{head}{tail}").replace('\n', ending);
                let expected = format!("{moved}{tail}").replace('\n', ending);
                let at = source.find("항목").unwrap();
                let (result, after) = apply(&source, at, Command::Tab);
                assert_eq!(result, expected);
                assert_eq!(after, result.find("항목").unwrap());
                assert_eq!(apply(&result, after, Command::BackTab), (source.clone(), at));
                let edit = indent_selected_lines(&source, at..at + "항목".len(), false).unwrap();
                let mut selected = source.clone();
                selected.replace_range(edit.range, &edit.replacement);
                assert_eq!(selected, expected);
                assert_eq!(&selected[edit.selection], "항목");
                if !fences(&source).is_empty() {
                    let blocks = fences(&result);
                    assert_eq!(blocks.len(), 1);
                    assert!(blocks[0].closing.is_some());
                    assert_eq!(&result[blocks[0].bytes.end..], "끝");
                }
            }
        }
    }

    #[test]
    fn an_item_cannot_capture_a_separate_fence_by_changing_parents() {
        for (source, key) in [
            ("1. 위\n2.  항목\n\n   ```rust\n코드\n```\n끝", Command::Tab),
            ("  - 항목\n\n  ~~~\n코드\n~~~\n끝", Command::BackTab),
        ] {
            let at = source.find("항목").unwrap();
            assert_eq!(apply(source, at, key), (source.to_owned(), at));
            let range = at..at + "항목".len();
            let edit = indent_selected_lines(source, range.clone(), key == Command::BackTab).unwrap();
            assert!(edit.range.is_empty() && edit.replacement.is_empty());
            assert_eq!(edit.selection, range);
        }
    }

    #[test]
    fn selection_tab_moves_bullets_tasks_and_code_lines() {
        let moved = |source: &str, selection: Range<usize>, outdent: bool| {
            let edit = indent_selected_lines(source, selection, outdent).unwrap();
            let mut result = source.to_owned();
            result.replace_range(edit.range, &edit.replacement);
            let selected = result[edit.selection].to_owned();
            (result, selected)
        };
        for (source, expected, columns) in [
            ("- 가\n- 나\n- 다", "- 가\n  - 나\n  - 다", 2),
            ("- [ ] 가\n- [ ] 나\n- [x] 다", "- [ ] 가\n  - [ ] 나\n  - [x] 다", 2),
            ("1. 가\n2. 나\n3. 다", "1. 가\n   1. 나\n   2. 다", 3),
        ] {
            let from = source.find('\n').unwrap() + 1;
            let (result, selected) = moved(source, from..source.len(), false);
            assert_eq!(result, expected);
            assert_eq!(selected, &expected[from + columns..]);
            assert_eq!(moved(&result, from + columns..result.len(), true).0, source);
        }
        // Code lines move by two spaces; blank lines and the fences do not.
        let code = "```text\nlet a = 1;\n\nlet b = 2;\n```\n뒤";
        let body = "```text\n".len().."```text\nlet a = 1;\n\nlet b = 2;".len();
        let (indented, selected) = moved(code, body.clone(), false);
        assert_eq!(indented, "```text\n  let a = 1;\n\n  let b = 2;\n```\n뒤");
        assert_eq!(selected, "let a = 1;\n\n  let b = 2;");
        let (restored, _) = moved(&indented, body.start..indented.find("\n```").unwrap(), true);
        assert_eq!(restored, code);
        // A selection that also covers ordinary text moves only what can move.
        let mixed = "문단\n- 항목\n끝";
        assert_eq!(moved(mixed, 0..mixed.len(), false).0, "문단\n  - 항목\n끝");
    }

    fn apply(source: &str, caret: usize, key: Command) -> (String, usize) {
        let edit = command(source, caret, key).unwrap_or_else(|| panic!("unhandled {key:?} at {caret} in {source:?}"));
        assert!(
            source.is_char_boundary(edit.range.start) && source.is_char_boundary(edit.range.end)
        );
        let mut result = source.to_string();
        result.replace_range(edit.range, &edit.replacement);
        assert!(result.is_char_boundary(edit.caret));
        (result, edit.caret)
    }
    #[test]
    fn pictures_leave_quoted_nested_and_empty_fences_intact() {
        let at = |source: &str, caret| picture_after_code(source, caret..caret);
        let opener = "```rust";
        assert_eq!(at(opener, 0), Some((opener.len(), Some("```".into()))));
        for ending in ["\n", "\r\n"] {
            for raw in [
                "```rust\n\n```",
                "> ```rust\n> 한글\n> ```",
                "- 항목\n  ~~~~\n  예시\n  ~~~~",
                "1. 위\n   1. 항목\n       ~~~rust\n      코드\n      ~~~",
            ] {
                let block = raw.replace('\n', ending);
                let after = format!("{block}{ending}");
                let note = format!("{after}본문");
                let inside = block.rfind('\n').unwrap() + 1 - ending.len();
                assert_eq!(at(&note, inside), Some((after.len(), None)));
                assert_eq!(at(&note, block.len()), Some((after.len(), None)));
                assert_eq!(at(&block, block.len()), Some((block.len(), None)));
                assert_eq!(at(&note, after.len()), None);
                assert_eq!(at(&after, after.len()), None);
            }
            for (raw, close) in [
                ("```rust\n", "```"),
                ("~~~rust\n    ~~~", "~~~"),
                ("> ~~~~rust\n> 한글", "> ~~~~"),
                ("- 항목\n  ```rust\n  예시", "  ```"),
            ] {
                let note = raw.replace('\n', ending);
                assert_eq!(
                    at(&note, note.len()),
                    Some((note.len(), Some(close.into())))
                );
            }
        }
    }

    #[test]
    fn typed_fence_protects_following_paragraph() {
        let source = "앞\n``\n뒤 텍스트";
        let at = "앞\n``".len();
        let edit = typed_fence(source, at, "`").unwrap();
        let mut result = source.to_string();
        result.replace_range(edit.range, &edit.replacement);
        assert_eq!(result, "앞\n```\n\n```\n뒤 텍스트");
        let (result, caret) = apply(&result, edit.caret, Command::Enter);
        assert_eq!(&result[caret..], "\n```\n뒤 텍스트");
        assert!(typed_fence("```\n``\ncode", 6, "`").is_none());
        let (result, caret) = typed("``\r\n뒤 텍스트", 2, "`\n");
        assert_eq!(result, "```\r\n\r\n```\r\n뒤 텍스트");
        assert_eq!(&result[caret..], "\r\n```\r\n뒤 텍스트");
    }

    #[test]
    fn fence_shortcut_creates_empty_body_and_normalizes_alias() {
        let (text, caret) = apply("```js", 5, Command::Enter);
        assert_eq!(text, "```javascript\n\n```");
        assert_eq!(&text[..caret], "```javascript\n");
        let (text, _) = apply("```my-Dsl", 9, Command::Enter);
        assert_eq!(text, "```my-Dsl\n\n```");
        let source = "앞\n\n```java\n\n뒤";
        let caret = source.find("java").unwrap() + 4;
        let (text, caret) = apply(source, caret, Command::Enter);
        assert_eq!(text, "앞\n\n```java\n\n```\n\n뒤");
        assert!(text[caret..].starts_with("\n```"));
    }
    #[test]
    fn code_tab_and_enter_do_not_create_markdown_lists() {
        let source = "```rust\n- literal\n```";
        let caret = source.find("\n```").unwrap();
        let (text, caret) = apply(source, caret, Command::Enter);
        assert_eq!(text, "```rust\n- literal\n\n```");
        let (text, _) = apply(&text, caret, Command::Tab);
        assert_eq!(text, "```rust\n- literal\n  \n```");
    }
    #[test]
    fn double_newline_exit_preserves_fence_and_moves_to_existing_paragraph() {
        let source = "```java\nhello\n\n\n```\n\n다음 문단";
        let caret = source.find("\n```").unwrap();
        let (text, caret) = apply(source, caret, Command::Enter);
        assert_eq!(text, "```java\nhello\n```\n\n다음 문단");
        assert_eq!(&text[caret..], "다음 문단");
    }
    #[test]
    fn double_newline_exit_creates_paragraph_at_eof() {
        let source = "```\na\n\n\n```";
        let caret = source.find("\n```").unwrap();
        let (text, caret) = apply(source, caret, Command::Enter);
        assert_eq!(text, "```\na\n```\n\n");
        assert_eq!(caret, text.len());
    }
    #[test]
    fn shift_enter_exits_from_middle_without_deleting_code() {
        let source = "```python\nprint('한글 😀')\n```";
        let caret = source.find("한글").unwrap();
        let (text, caret) = apply(source, caret, Command::ShiftEnter);
        assert_eq!(text, format!("{source}\n\n"));
        assert_eq!(caret, text.len());
    }
    #[test]
    fn unclosed_fence_can_exit_and_close_safely() {
        let source = "~~~rust\nfn main() {}\n\n";
        let (text, caret) = apply(source, source.len(), Command::Enter);
        assert_eq!(text, "~~~rust\nfn main() {}\n~~~\n\n");
        assert_eq!(caret, text.len());
    }
    #[test]
    fn ordered_task_and_nested_list_continue() {
        for (source, expected) in [
            ("- 내용", "- 내용\n- "),
            ("  * 내용", "  * 내용\n  * "),
            ("1. 가\n9. 내용", "1. 가\n2. 내용\n3. "),
            ("1) 내용", "1) 내용\n2) "),
            ("- [x] 완료", "- [x] 완료\n- [ ] "),
        ] {
            let (text, caret) = apply(source, source.len(), Command::Enter);
            assert_eq!(text, expected);
            assert_eq!(caret, text.len());
        }
    }

    #[test]
    fn enter_before_completed_task_keeps_the_check_with_its_text() {
        for newline in ["\n", "\r\n"] {
            for (before, after) in [
                ("앞\n\n- [x] 첫😀", "앞\n\n- [ ] \n- [x] 첫😀"),
                ("+ 부모\n  + [X] 첫😀", "+ 부모\n  + [ ] \n  + [X] 첫😀"),
                ("1. [x] 첫😀\n2. 다음", "1. [ ] \n2. [x] 첫😀\n3. 다음"),
            ] {
                let source = before.replace('\n', newline);
                let (text, caret) = apply(&source, source.find('첫').unwrap(), Command::Enter);
                assert_eq!(text, after.replace('\n', newline));
                assert_eq!(caret, text.find('첫').unwrap());
            }
        }
    }

    #[test]
    fn literal_code_is_not_a_list_or_quote() {
        for example in [
            "    - 예제",
            "    > 예제",
            "    - [x] 예제",
            "\t+ 예제",
            "    1. 예제",
        ] {
            let start = example.find('예').unwrap();
            for key in [
                Command::Tab,
                Command::BackTab,
                Command::Backspace,
                Command::Enter,
            ] {
                assert!(
                    command(example, start, key).is_none(),
                    "{key:?} in {example:?}"
                );
            }
            assert!(command(example, example.len(), Command::Enter).is_none());
        }
    }
    /// One Enter in a quote goes one row down, to a line that is no quote
    /// line. The source keeps the blank line that ends the quote. The note
    /// hides it and the caret is on the line after it; where the quote ends
    /// the note, that blank line is the row the caret is on. On a quote
    /// line with nothing written the quote ends in place.
    #[test]
    fn quote_enter_moves_one_line_down() {
        use super::super::markdown_shortcuts::{blocks, quote_gaps, quote_tail};
        for (source, at, expected, rest) in [
            ("> 인용", "> 인용".len(), "> 인용\n\n", "\n"),
            ("> 인용\n", "> 인용".len(), "> 인용\n\n", "\n"),
            ("> 인용\n다음", "> 인용".len(), "> 인용\n\n\n다음", "\n다음"),
            // A blank line that is there already is the one that ends the quote.
            ("> 인용\n\n다음", "> 인용".len(), "> 인용\n\n\n다음", "\n다음"),
            ("> 인용\n\n", "> 인용".len(), "> 인용\n\n\n", "\n"),
            ("> 인용\n> 둘째", "> 인용".len(), "> 인용\n\n\n> 둘째", "\n> 둘째"),
            ("> 앞뒤", "> 앞".len(), "> 앞\n\n뒤", "뒤"),
            ("> 앞뒤\n다음", "> 앞".len(), "> 앞\n\n뒤\n다음", "뒤\n다음"),
            ("> > 겹친 인용", "> > 겹친 인용".len(), "> > 겹친 인용\n\n", "\n"),
            ("앞\r\n> 인용", "앞\r\n> 인용".len(), "앞\r\n> 인용\r\n\r\n", "\r\n"),
            ("> 인용\n> ", "> 인용\n> ".len(), "> 인용\n\n", "\n"),
            ("> 인용\n> \n", "> 인용\n> ".len(), "> 인용\n\n\n", "\n"),
            ("> 인용\n> \n다음", "> 인용\n> ".len(), "> 인용\n\n\n다음", "\n다음"),
            ("> 인용\n> \n\n다음", "> 인용\n> ".len(), "> 인용\n\n\n다음", "\n다음"),
            ("> 인용\n> \n\n", "> 인용\n> ".len(), "> 인용\n\n\n", "\n"),
        ] {
            let (text, caret) = apply(source, at, Command::Enter);
            assert_eq!(text, expected, "{source:?}");
            assert_eq!(&text[caret..], rest, "{source:?}");
            let line = text[..caret].rfind('\n').map_or(0, |n| n + 1);
            let lines = blocks(&text);
            assert!(lines.iter().all(|block| block.bytes.start != line), "the caret is on a quote line in {text:?}");
            assert!(
                quote_gaps(&text, &lines).iter().any(|gap| gap.end == line) || quote_tail(&text, &lines) == Some(line),
                "no blank line ends the quote above the caret in {text:?}"
            );
        }
        // Shift+Enter is the key that keeps writing the quote.
        assert_eq!(apply("> 인용", "> 인용".len(), Command::ShiftEnter).0, "> 인용\n> ");
        // A quote line with nothing written that is under no quote line.
        assert_eq!(apply("앞\n> ", "앞\n> ".len(), Command::Enter), ("앞\n".to_owned(), "앞\n".len()));
    }
    #[test]
    fn empty_list_enter_and_prefix_backspace_become_paragraph() {
        for source in ["- ", "1. ", "- [ ] ", "> "] {
            assert_eq!(
                apply(source, source.len(), Command::Enter),
                (String::new(), 0)
            );
        }
        let source = "앞 😀\n- [x] 한글";
        let caret = source.find("한글").unwrap();
        let (text, caret) = apply(source, caret, Command::Backspace);
        assert_eq!(text, "앞 😀\n한글");
        assert_eq!(&text[caret..], "한글");
    }
    /// A-3, L-1, L-2, M-1. A numbered line is an item only in a list that
    /// starts with `1.`, and the lists a key changes keep their count.
    #[test]
    fn numbered_lists_keep_their_count() {
        // A date and a number under a paragraph are text: Enter adds no item.
        for source in ["2025. 11. 28. 회의록", "글\n2. 항목", "3. 셋"] {
            assert!(command(source, source.len(), Command::Enter).is_none(), "{source:?}");
        }
        // An item added in the middle moves the numbers below it.
        let source = "1. a\n2. b\n3. c";
        let (text, caret) = apply(source, 4, Command::Enter);
        assert_eq!((text.as_str(), caret), ("1. a\n2. \n3. b\n4. c", 8));
        // Going in under an item starts a list at that item's text; the
        // items left behind close up.
        let (text, caret) = apply(source, source.find('b').unwrap(), Command::Tab);
        assert_eq!(text, "1. a\n   1. b\n2. c");
        assert_eq!(&text[caret..caret + 1], "b");
        let (text, _) = apply(&text, caret, Command::BackTab);
        assert_eq!(text, source);
        let (text, _) = apply("1. a\n   1. b\n2. c\n3. d", "1. a\n   1. b\n2. c".len(), Command::Tab);
        assert_eq!(text, "1. a\n   1. b\n   2. c\n2. d");
        assert!(command("10. a\n11. b", "10. a\n11. b".len(), Command::Tab).is_none(), "a list that does not start with one is text");
        // An item taken out from between its siblings leaves the ones that
        // follow under it, as a list of their own.
        let (text, _) = apply("1. a\n   1. x\n   2. y\n   3. z", "1. a\n   1. x\n   2. y".len(), Command::BackTab);
        assert_eq!(text, "1. a\n   1. x\n2. y\n   1. z");
        // The first item made a paragraph: the list starts at the next one.
        let (text, caret) = apply("1. a\n2. b\n3. c", 3, Command::Backspace);
        assert_eq!((text.as_str(), caret), ("a\n1. b\n2. c", 0));
        // A list elsewhere in the note is left as it was written.
        let (text, _) = apply("1. 가\n1. 나\n\n글\n\n1. a", "1. 가\n1. 나\n\n글\n\n1. a".len(), Command::Enter);
        assert_eq!(text, "1. 가\n1. 나\n\n글\n\n1. a\n2. ");
    }
    #[test]
    fn list_split_in_middle_and_crlf_preserve_offsets() {
        let source = "앞\r\n- 가나다";
        let caret = source.find("다").unwrap();
        let (text, caret) = apply(source, caret, Command::Enter);
        assert_eq!(text, "앞\r\n- 가나\r\n- 다");
        assert_eq!(&text[caret..], "다");
    }

    #[test]
    fn renumbering_across_ten_keeps_subitems_under_their_parent() {
        for ending in ["\n", "\r\n"] {
            let head = (1..=8)
                .map(|n| format!("{n}. 항목"))
                .collect::<Vec<_>>()
                .join(ending);
            let children = [
                "1. 자식😀",
                "   - 하위",
                "2. 자식",
                "",
                "```",
                "  코드",
                "```",
            ];
            let nested = |indent: &str| {
                children
                    .iter()
                    .map(|line| {
                        if line.is_empty() {
                            String::new()
                        } else {
                            format!("{indent}{line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(ending)
            };
            let source = [head.as_str(), "9. 부모", &nested("   "), "10. 마지막"].join(ending);
            let (text, caret) = apply(&source, head.len(), Command::Enter);
            let expected = [
                head.as_str(),
                "9. ",
                "10. 부모",
                &nested("    "),
                "11. 마지막",
            ]
            .join(ending);
            assert_eq!(text, expected);
            assert_eq!(&text[..caret], format!("{head}{ending}9. "));
            let lines = super::super::block_lines(&text);
            assert_eq!(lines.last().unwrap().ordinal, Some(11));
            assert_ne!(lines[9].list, lines[10].list);
        }
    }
    #[test]
    fn invalid_offsets_plain_text_and_code_backspace_pass_through() {
        assert!(command("한글", 1, Command::Enter).is_none());
        assert!(command("hello", 50, Command::Enter).is_none());
        assert!(typed_fence("```\r\na\r\nb\r\n```", 7, "`").is_none());
        assert!(command("not a list", 10, Command::Enter).is_none());
        let source = "```text\n- item\n```";
        assert!(command(source, source.find("item").unwrap(), Command::Backspace).is_none());
    }
    #[test]
    fn empty_code_backspace_removes_whole_block() {
        let source = "before\n\n```text\n\n```\n\nafter";
        let caret = source.find("```text\n").unwrap() + "```text\n".len();
        let (text, caret) = apply(source, caret, Command::Backspace);
        assert_eq!(text, "before\n\n\nafter");
        assert_eq!(&text[caret..], "\nafter");
    }
    #[test]
    fn enter_at_heading_start_preserves_existing_heading() {
        let source = "앞 😀\n\n## 제목";
        let caret = source.find("제목").unwrap();
        let (text, caret) = apply(source, caret, Command::Enter);
        assert_eq!(text, "앞 😀\n\n\n## 제목");
        assert_eq!(&text[caret..], "제목");
    }
    #[test]
    fn crlf_code_enter_and_exit_preserve_line_endings() {
        let source = "```rust\r\n한글\r\n\r\n\r\n```\r\n\r\n다음";
        let caret = source.find("\r\n```").unwrap();
        let (text, caret) = apply(source, caret, Command::Enter);
        assert_eq!(text, "```rust\r\n한글\r\n```\r\n\r\n다음");
        assert_eq!(&text[caret..], "다음");
    }
    #[test]
    fn tab_in_imported_empty_code_keeps_closing_fence() {
        let source = "```java\n```";
        let (text, caret) = apply(source, "```java\n".len(), Command::Tab);
        assert_eq!(text, "```java\n  \n```");
        assert_eq!(&text[caret..], "\n```");
    }
    #[test]
    fn backspace_at_code_body_start_cannot_corrupt_language() {
        for source in [
            "```java\nX\n```",
            "~~~python\r\n한글\r\n~~~",
            "```rust\nfn main() {}",
        ] {
            let caret = source.find('\n').unwrap() + 1;
            let (text, after) = apply(source, caret, Command::Backspace);
            assert_eq!(text, source);
            assert_eq!(after, caret);
        }
    }

    /// Keys as the editor handles them: a fence mark through `typed_fence`,
    /// Enter through `command`, anything else as plain typing.
    fn typed(source: &str, caret: usize, keys: &str) -> (String, usize) {
        let (mut text, mut caret) = (source.to_string(), caret);
        for key in keys.chars() {
            let key = key.to_string();
            let edit = match key.as_str() {
                "\n" => command(&text, caret, Command::Enter),
                _ => typed_fence(&text, caret, &key),
            };
            match edit {
                Some(edit) => {
                    text.replace_range(edit.range, &edit.replacement);
                    caret = edit.caret;
                }
                None => {
                    text.insert_str(caret, &key);
                    caret += key.len();
                }
            }
        }
        (text, caret)
    }

    /// K-1: the third backtick closed the block already. The closing fence a
    /// writer then types by hand must not close it a second time and leave
    /// the first one to open a block over the rest of the note.
    #[test]
    fn k1_a_closing_fence_typed_by_hand_leaves_the_block() {
        let (text, caret) = typed("앞\n\n뒤 문단\n또 문단", "앞\n".len(), "```\ncode\n```");
        assert_eq!(text, "앞\n```\ncode\n```\n\n\n뒤 문단\n또 문단");
        assert_eq!(&text[caret..], "\n뒤 문단\n또 문단");
        let blocks = fences(&text);
        assert!(blocks.len() == 1 && blocks[0].closing.is_some(), "{blocks:?}");
        // With nothing else in the block it stays, empty.
        let (text, caret) = typed("```\n\n```\n뒤", 4, "```");
        assert_eq!((text.as_str(), &text[caret..]), ("```\n\n```\n\n\n뒤", "\n뒤"));
        // Further up, the code below keeps a block of its own.
        let source = "```rust\na\n``\nb\n```\n뒤";
        let (text, caret) = typed(source, source.find("``\nb").unwrap() + 2, "`");
        assert_eq!(text, "```rust\na\n```\n\n```rust\nb\n```\n뒤");
        assert_eq!(&text[caret..], "\n```rust\nb\n```\n뒤");
        for ending in ["\n", "\r\n"] {
            let source = format!("  ~~~{ending}  가{ending}  ~~{ending}  ~~~{ending}뒤");
            let (text, caret) = typed(&source, source.find(&format!("~~{ending}  ~~~")).unwrap() + 2, "~");
            assert_eq!(text, format!("  ~~~{ending}  가{ending}  ~~~{ending}{ending}{ending}뒤"));
            assert_eq!(&text[caret..], format!("{ending}뒤"));
        }
        // Marks that close nothing are typed as they are.
        for (source, at, key) in [("```\n``\n```", 6, "~"), ("~~~\n``\n~~~", 6, "`"), ("````\n``\n````", 7, "`"), ("```\nx``\n```", 7, "`"), ("```\n``\ncode", 6, "`")] {
            assert!(typed_fence(source, at, key).is_none(), "{source:?}");
        }
    }

    /// K-1: Backspace right after the third backtick takes back the block
    /// it made, not one mark of a block that stays closed.
    #[test]
    fn k1_backspace_behind_a_new_fence_takes_the_block_back() {
        let (text, caret) = typed("앞\n\n뒤 문단", "앞\n".len(), "```");
        assert_eq!(text, "앞\n```\n\n```\n뒤 문단");
        assert_eq!(apply(&text, caret, Command::Backspace), ("앞\n``\n뒤 문단".to_string(), "앞\n``".len()));
        assert_eq!(apply("```\n\n```", 3, Command::Backspace), ("``".to_string(), 2));
        // A block that holds code keeps its marks.
        let source = "```\ncode\n```\n뒤";
        assert_eq!(apply(source, 3, Command::Backspace), (source.to_string(), 3));
        // One that nothing closes is text again without the mark.
        assert_eq!(apply("앞\n```", "앞\n```".len(), Command::Backspace), ("앞\n``".to_string(), "앞\n``".len()));
        assert_eq!(apply("```\ncode", 3, Command::Backspace), ("``\ncode".to_string(), 2));
        // The name of a language is deleted like any text.
        assert!(command("```py\n\n```", 5, Command::Backspace).is_none());
    }

    /// K-5: a new line of code in a list item or a quote starts where its
    /// block stands. At the left edge it would end the item or the quote,
    /// and the closing fence would open a block over the rest of the note.
    #[test]
    fn k5_enter_in_contained_code_stays_in_the_container() {
        for (source, line, expected) in [
            ("- 항목\n  ```rust\n  let a = 1;\n  ```\n- 다음\n\n뒤", "  let a = 1;", "\n  "),
            ("1. 항목\n   ```\n   code\n   ```\n\n뒤", "   code", "\n   "),
            ("10. 항목\n    ```\n    code\n    ```\n\n뒤", "    code", "\n    "),
            ("> ```rust\n> let a = 1;\n> ```\n\n뒤", "> let a = 1;", "\n> "),
            ("- ```rust\n  let a = 1;\n  ```\n\n뒤", "  let a = 1;", "\n  "),
            ("- 가\n  - 나\n    ```\n    code\n    ```\n\n뒤", "    code", "\n    "),
            ("> - 가\n>   ```\n>   code\n>   ```\n\n뒤", ">   code", "\n>   "),
        ] {
            let caret = source.find(line).unwrap() + line.len();
            let (text, after) = apply(source, caret, Command::Enter);
            assert_eq!(&text[caret..after], expected, "{source:?}");
            // Code typed on the new line is in the same block, and the
            // text below the block is still text.
            let mut text = text;
            text.insert_str(after, "more");
            let codes: Vec<String> = super::super::parse(&text).into_offset_iter().filter_map(|(event, range)| {
                matches!(event, pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_))).then(|| text[range].to_string())
            }).collect();
            assert_eq!(codes.len(), 1, "{text:?}");
            assert!(codes[0].contains("more") && !codes[0].contains('뒤'), "{text:?}");
            // The paragraph below is text to every key. None of them reads
            // the closing fence of the block above as the start of a block.
            for key in [Command::Enter, Command::ShiftEnter, Command::Tab, Command::BackTab, Command::Backspace] {
                assert!(command(source, source.len(), key).is_none(), "{key:?} below {source:?}");
            }
            let blocks = fences(source);
            assert!(blocks.len() == 1 && blocks[0].closing.is_some(), "{source:?}: {blocks:?}");
            let block = &source[blocks[0].bytes.clone()];
            assert!(block.ends_with("```\n") && !block.contains('뒤') && !block.contains("다음"), "{source:?}: {block:?}");
        }
        // Outside a container nothing is added.
        let source = "```\ncode\n```";
        assert_eq!(apply(source, 8, Command::Enter).0, "```\ncode\n\n```");
    }

    #[test]
    fn code_in_a_list_item_keeps_the_indentation_of_its_block() {
        // Shift-Tab takes the code's own indentation, not the block's.
        let source = "- 항목\n  ```\n    code\n  ```\n- 다음";
        let (text, caret) = apply(source, source.find("code").unwrap(), Command::BackTab);
        assert_eq!(text, "- 항목\n  ```\n  code\n  ```\n- 다음");
        assert_eq!(apply(&text, caret, Command::BackTab), (text.clone(), caret));
        let edit = indent_selected_lines(&text, text.find("code").unwrap()..text.find("code").unwrap() + 4, true).unwrap();
        assert!(edit.range.is_empty() && edit.replacement.is_empty());
        // Enter after two blank lines leaves the block.
        let source = "- 항목\n  ```\n  code\n  \n  \n  ```\n\n뒤";
        let (text, caret) = apply(source, source.find("\n  ```\n\n").unwrap(), Command::Enter);
        assert_eq!(text, "- 항목\n  ```\n  code\n  ```\n\n뒤");
        assert_eq!(&text[caret..], "뒤");
        // The shortcut typed in an item makes its block there.
        let source = "- 항목\n  ```js";
        let (text, caret) = apply(source, source.len(), Command::Enter);
        assert_eq!(text, "- 항목\n  ```javascript\n  \n  ```");
        assert_eq!(&text[caret..], "\n  ```");
        // Backspace before the code of a line joins it to the line above.
        // One space less would put the line outside the item and its block.
        let source = "- 항목\n  ```\n  a\n  b\n  ```\n\n뒤";
        let (text, caret) = apply(source, source.find("b\n").unwrap(), Command::Backspace);
        assert_eq!(text, "- 항목\n  ```\n  ab\n  ```\n\n뒤");
        assert_eq!(&text[caret..], "b\n  ```\n\n뒤");
        // Before the first line of code there is nothing to join.
        let at = source.find("a\n").unwrap();
        assert_eq!(apply(source, at, Command::Backspace), (source.to_string(), at));
    }

    /// K-1 in a quote or a list item: the closing fence typed by hand closes
    /// the block there, and what it leaves stays in the container.
    #[test]
    fn k1_a_closing_fence_typed_in_a_container_leaves_the_block() {
        let closed = |text: &str| {
            let blocks = fences(text);
            assert!(blocks.iter().all(|block| block.closing.is_some() && !text[block.bytes.clone()].contains('뒤')), "{text:?}: {blocks:?}");
            blocks.len()
        };
        // On the last line the typed marks go and the caret leaves below.
        let source = "> ```\n> code\n> ``\n> ```\n\n뒤";
        let (text, caret) = typed(source, source.find("> ``\n").unwrap() + 4, "`");
        assert_eq!(text, "> ```\n> code\n> ```\n\n\n\n뒤");
        assert_eq!(&text[caret..], "\n\n뒤");
        assert_eq!(closed(&text), 1);
        // Further up, the code below keeps a block of its own.
        let source = "> ```\n> a\n> ``\n> b\n> ```\n\n뒤";
        let (text, caret) = typed(source, source.find("> ``\n").unwrap() + 4, "`");
        assert_eq!(text, "> ```\n> a\n> ```\n>\n> ```\n> b\n> ```\n\n뒤");
        assert_eq!(&text[caret..], "\n> ```\n> b\n> ```\n\n뒤");
        assert_eq!(closed(&text), 2);
        let source = "- 항목\n  ```rust\n  a\n  ``\n  b\n  ```\n\n뒤";
        let (text, caret) = typed(source, source.find("``\n  b").unwrap() + 2, "`");
        assert_eq!(text, "- 항목\n  ```rust\n  a\n  ```\n\n  ```rust\n  b\n  ```\n\n뒤");
        assert_eq!(&text[caret..], "\n  ```rust\n  b\n  ```\n\n뒤");
        assert_eq!(closed(&text), 2);
    }
}
