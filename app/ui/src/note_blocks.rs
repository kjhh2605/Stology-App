//! Line-based note blocks, the rows attachments share with one side block, and
//! source-preserving block moves. Pure string logic; the editor supplies the
//! ranges it actually renders as code, tables, images and rules.
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Blank,
    Text,
    Item,
    Code,
    Table,
    Image,
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// Whole source lines. Tables and images keep their one blank separator,
    /// and a quote line the hidden blank line under it (see `join_gaps`).
    pub bytes: Range<usize>,
    pub kind: Kind,
    /// Leading whitespace of a list item. Deeper items move with their parent.
    pub indent: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Full,
    Left,
    Right,
}

/// An attachment and the blocks that sit in the other column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub media: usize,
    /// The side blocks, in block indices; empty when nothing sits beside it.
    pub side: Range<usize>,
    pub placement: Placement,
}

fn blank(line: &str) -> bool {
    line.trim_matches([' ', '\t', '\r', '\n']).is_empty()
}

fn item_indent(line: &str) -> Option<usize> {
    let indent = line.bytes().take_while(|b| matches!(b, b' ' | b'\t')).count();
    let rest = line[indent..].as_bytes();
    let bullet = matches!(rest.first(), Some(b'-' | b'+' | b'*')) && rest.get(1) == Some(&b' ');
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    let numbered = (1..=9).contains(&digits)
        && matches!(rest.get(digits), Some(b'.' | b')'))
        && rest.get(digits + 1) == Some(&b' ');
    (bullet || numbered).then_some(indent)
}

/// `structures` are sorted, rendered ranges of code, tables, standalone image
/// links and rules. Every other line is its own block.
pub fn blocks(source: &str, structures: &[(Range<usize>, Kind)]) -> Vec<Block> {
    let mut result = Vec::new();
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        lines.push(offset..offset + line.len());
        offset += line.len();
    }
    let mut next = 0;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].clone();
        while structures.get(next).is_some_and(|(range, _)| range.end <= line.start) {
            next += 1;
        }
        let structure = structures
            .get(next)
            .filter(|(range, _)| range.start < line.end && range.start >= line.start);
        if let Some((range, kind)) = structure {
            let mut end = index;
            while end + 1 < lines.len() && lines[end].end < range.end {
                end += 1;
            }
            if matches!(kind, Kind::Table | Kind::Image)
                && lines.get(end + 1).is_some_and(|l| blank(&source[l.clone()]))
                && source[..lines[end].end].ends_with('\n')
            {
                end += 1;
            }
            result.push(Block { bytes: line.start..lines[end].end, kind: *kind, indent: 0 });
            index = end + 1;
            next += 1;
            continue;
        }
        let raw = &source[line.clone()];
        let (kind, indent) = if blank(raw) {
            (Kind::Blank, 0)
        } else if let Some(indent) = item_indent(raw) {
            (Kind::Item, indent)
        } else {
            (Kind::Text, 0)
        };
        result.push(Block { bytes: line, kind, indent });
        index += 1;
    }
    result
}

/// Count each of `gaps`, the hidden blank lines under quotes, to the quote
/// line above it: the two move, go and are copied together, and the blank
/// line has no handle of its own.
pub fn join_gaps(blocks: &mut Vec<Block>, gaps: &[Range<usize>]) {
    if gaps.is_empty() {
        return;
    }
    // Both runs are in document order. Fold each matching line into the
    // previous block in place, without shifting the rest of the note.
    let mut gaps = gaps.iter().peekable();
    blocks.dedup_by(|line, previous| {
        while gaps.peek().is_some_and(|gap| gap.start < line.bytes.start) {
            gaps.next();
        }
        if previous.bytes.end != line.bytes.start || gaps.peek().copied() != Some(&line.bytes) {
            return false;
        }
        previous.bytes.end = line.bytes.end;
        gaps.next();
        true
    });
}

pub fn block_at(blocks: &[Block], byte: usize) -> Option<usize> {
    let index = blocks.partition_point(|block| block.bytes.end <= byte);
    match blocks.get(index) {
        Some(block) => (block.bytes.start <= byte).then_some(index),
        None => index.checked_sub(1),
    }
}

/// A list item together with the deeper items that follow it.
pub fn subtree(blocks: &[Block], index: usize) -> Range<usize> {
    let mut end = index + 1;
    if blocks[index].kind == Kind::Item {
        while blocks.get(end).is_some_and(|b| b.kind == Kind::Item && b.indent > blocks[index].indent) {
            end += 1;
        }
    }
    index..end
}

/// Lines of text stack in a column. Any other block is a column on its own.
pub fn stacks(kind: Kind) -> bool {
    matches!(kind, Kind::Blank | Kind::Text | Kind::Item)
}

/// Give each placed attachment the blocks that follow it as its side blocks.
/// `placed` answers the placement and how many side blocks the attachment
/// asks for. Only lines of text stack: a column ends at the first block that
/// is not one, which also is the whole column when it comes first. A rule
/// always takes a whole row, and a side block starts no row of its own.
pub fn rows(blocks: &[Block], placed: impl Fn(usize) -> Option<(Placement, usize)>) -> Vec<Row> {
    let mut result = Vec::new();
    let mut index = 0;
    while index < blocks.len() {
        if let Some((placement, wanted)) = placed(index) {
            let first = index + 1;
            let mut end = first;
            if placement != Placement::Full && blocks.get(first).is_some_and(|b| b.kind != Kind::Rule) {
                end += 1;
                if stacks(blocks[first].kind) {
                    while end - first < wanted && blocks.get(end).is_some_and(|b| stacks(b.kind)) {
                        end += 1;
                    }
                }
            }
            result.push(Row { media: index, side: first..end, placement });
            index = end;
        } else {
            index += 1;
        }
    }
    result
}

/// How many blocks can stack beside the attachment at `media`: the lines of
/// text that follow it without a break.
pub fn column_room(blocks: &[Block], media: usize) -> usize {
    blocks[media + 1..].iter().take_while(|block| stacks(block.kind)).count()
}

/// Block order once `moving` goes in front of `target` (`None` takes them
/// out), and the positions the moved blocks land at.
fn order(count: usize, moving: &[usize], target: Option<usize>) -> (Vec<usize>, Range<usize>) {
    // Moving indices are unique and sorted. A move of the whole note must
    // not test every block against all the selected ones.
    let mut skip = moving.iter().copied().peekable();
    let mut order = Vec::with_capacity(count);
    let mut landing = 0..0;
    for index in 0..=count {
        if target == Some(index) {
            landing = order.len()..order.len() + moving.len();
            order.extend_from_slice(moving);
        }
        if index < count && skip.next_if_eq(&index).is_none() {
            order.push(index);
        }
    }
    (order, landing)
}

/// How many side blocks a row has after the same move as `reordered`. A
/// column keeps the blocks it had that stay where they follow its attachment.
/// Moved blocks are in a column only when they were dropped into the one of
/// `joining`, or moved along with their own attachment. An attachment moved
/// away from its column starts over with the one block that follows it.
/// Returns `(media, count)` for the rows whose count changes.
pub fn side_counts(
    blocks: &[Block],
    rows: &[Row],
    moving: &[usize],
    target: Option<usize>,
    joining: Option<usize>,
) -> Vec<(usize, usize)> {
    if moving.is_empty() || rows.iter().all(|row| row.placement == Placement::Full) {
        return Vec::new();
    }
    let (order, landing) = order(blocks.len(), moving, target);
    rows.iter().filter(|row| row.placement != Placement::Full).filter_map(|row| {
        let media = moving.binary_search(&row.media);
        let at = match media {
            Ok(_) if target.is_none() => return None,
            Ok(index) => landing.start + index,
            Err(removed_before) => {
                let kept = row.media - removed_before;
                if kept >= landing.start { kept + landing.len() } else { kept }
            }
        };
        let mut count = 0;
        for (position, block) in order.iter().enumerate().skip(at + 1) {
            let kind = blocks[*block].kind;
            let member = if landing.contains(&position) {
                joining == Some(row.media) || (media.is_ok() && row.side.contains(block))
            } else {
                row.side.contains(block)
            };
            if !member || kind == Kind::Rule || (count > 0 && !stacks(kind)) {
                break;
            }
            count += 1;
            if !stacks(kind) {
                break;
            }
        }
        let count = count.max(1);
        (count != row.side.len().max(1)).then_some((row.media, count))
    }).collect()
}

/// A change to the text of a note: `text` goes where `range` was. `caret` is
/// where the writer stood when it was made.
pub struct Change<'a> {
    pub range: Range<usize>,
    pub text: &'a str,
    pub caret: Option<usize>,
}

/// Whether writing `text` over `edit` of `line`, which stands under the line
/// `above`, can change which lines are blocks. A line break put in or taken
/// out does. So does a line that starts or stops being a quote, or the blank
/// line under one: the note hides that line and counts it to the quote (see
/// `join_gaps`).
pub fn regroups(above: &str, line: &str, edit: Range<usize>, text: &str) -> bool {
    if text.contains('\n') || line[edit.clone()].contains('\n') {
        return true;
    }
    let quote = |parts: [&str; 3]| {
        let mut rest = parts.into_iter().flat_map(str::chars).skip_while(|c| matches!(c, ' ' | '\t'));
        rest.next() == Some('>') && rest.next() == Some(' ')
    };
    let empty = |parts: [&str; 3]| parts.into_iter().all(blank);
    let (was, now) = ([&line[..edit.start], &line[edit.clone()], &line[edit.end..]], [&line[..edit.start], text, &line[edit.end..]]);
    quote(was) != quote(now) || (empty(was) != empty(now) && quote([above, "", ""]))
}

/// How many blocks a column of side text holds once `change` is made: lines
/// typed, pasted or joined inside a column stay in it, so the blocks below
/// the row never move up beside the attachment and none of the column's fall
/// below it. `structure` gives the blocks of the changed note: a quote and
/// the hidden blank line under it are one, so the count is taken from them
/// and not from the line breaks. `full` says a column already reaches the
/// bottom of its attachment; lines added below its last one then start below
/// the row. Returns the attachment's block and its count, or `None` outside
/// a column.
pub fn side_after_edit(
    source: &str,
    blocks: &[Block],
    rows: &[Row],
    change: &Change,
    structure: impl Fn(&str) -> Vec<Block>,
    full: impl Fn(&Row) -> bool,
) -> Option<(usize, usize)> {
    let (edit, text) = (change.range.clone(), change.text);
    let row = rows.iter().find(|row| {
        !row.side.is_empty()
            && stacks(blocks[row.side.start].kind)
            && blocks[row.side.start].bytes.start <= edit.start
            && edit.start <= blocks[row.side.end - 1].bytes.end
    })?;
    let start = blocks[row.side.start].bytes.start;
    let tail = blocks[row.side.end - 1].bytes.clone();
    // The line break that ends the column, or the end of a note without one.
    let last = if source[..tail.end].ends_with('\n') { tail.end - 1 } else { tail.end };
    // Enter at the end of a quote writes its line break behind the blank line
    // that ends the quote, and so behind the column that the quote ends. The
    // line it opens is the next one of the column the caret was in.
    let behind = edit.is_empty() && edit.start == tail.end && last < tail.end
        && change.caret.is_some_and(|caret| tail.start <= caret && caret < tail.end);
    if edit.start > last && !behind {
        return None;
    }
    if edit.is_empty() && edit.start >= tail.start && full(row) {
        return Some((row.media, row.side.len()));
    }
    let mut changed = String::with_capacity(source.len() + text.len());
    changed.push_str(&source[..edit.start]);
    changed.push_str(text);
    changed.push_str(&source[edit.end..]);
    // Where the column ends now: at the line break that ended it, or, when
    // that one went, in the line that what followed it has joined.
    let joined = behind || edit.end > last;
    let end = if joined { edit.start + text.len() } else { last + text.len() - edit.len() };
    // A line that starts right there is the column's last one, unless the
    // change itself ended the column with a line break.
    let open = !(joined && text.ends_with('\n'));
    let count = structure(&changed)
        .iter()
        .filter(|block| start <= block.bytes.start && (block.bytes.start < end || (open && block.bytes.start == end)))
        .count()
        // The empty last line of a note is no block, and a line all the same.
        + usize::from(open && end == changed.len() && changed.ends_with('\n'));
    Some((row.media, count.max(1)))
}

/// Reorder whole blocks. `moving` holds ascending block indices and `target`
/// the block they go in front of (`blocks.len()` for the end); `None` deletes
/// them. Returns the new source and where the moved text now starts and ends.
pub fn reordered(
    source: &str,
    blocks: &[Block],
    moving: &[usize],
    target: Option<usize>,
) -> Option<(String, Range<usize>)> {
    if moving.is_empty() || moving.iter().any(|i| *i >= blocks.len()) || target.is_some_and(|t| t > blocks.len()) {
        return None;
    }
    let (order, landing) = order(blocks.len(), moving, target);
    if order.iter().copied().eq(0..blocks.len()) {
        return None;
    }
    let newline = if source.contains("\r\n") { "\r\n" } else { "\n" };
    let mut result = String::with_capacity(source.len() + 8);
    let mut moved = 0..0;
    let quoted = |index: usize| {
        blocks[index].kind == Kind::Text && source[blocks[index].bytes.clone()].trim_start_matches([' ', '\t']).starts_with("> ")
    };
    for (position, block) in order.iter().enumerate() {
        if position == landing.start {
            moved.start = result.len();
        }
        let mut text = &source[blocks[*block].bytes.clone()];
        let last = position + 1 == order.len();
        // The blank line under a quote parts it from what follows. At the
        // end of the note nothing does, and the line would be a row there.
        if let Some(line) = text.split_inclusive('\n').next().filter(|line| last && quoted(*block) && blank(&text[line.len()..])) {
            text = line;
        }
        result.push_str(text);
        if !last && !text.ends_with('\n') {
            result.push_str(newline);
        }
        // A table swallows the next line unless a blank line ends it.
        if !last && blocks[*block].kind == Kind::Table && !blank(result.rsplit_terminator('\n').next().unwrap_or("")) {
            result.push_str(newline);
        }
        // So does a quote: a line that comes to stand right under one is
        // read as more of it, and an empty one as the hidden line that ends
        // it, a row and a block less. What stood there already stays as
        // written.
        if let Some(next) = order.get(position + 1).copied().filter(|next| *next != *block + 1) {
            let swallowed = matches!(blocks[next].kind, Kind::Table | Kind::Image | Kind::Blank) || (blocks[next].kind == Kind::Text && !quoted(next));
            if quoted(*block) && swallowed && !blank(result.rsplit_terminator('\n').next().unwrap_or("")) {
                result.push_str(newline);
            }
        }
        if position + 1 == landing.end {
            moved.end = result.len();
        }
    }
    Some((result, moved))
}

/// The blocks from `a` to `b`, whichever comes first, each list item with
/// its deeper items.
pub fn span(blocks: &[Block], a: usize, b: usize) -> Range<usize> {
    let (first, last) = (a.min(b), a.max(b));
    let mut end = first;
    while end <= last {
        end = subtree(blocks, end).end;
    }
    first..end
}

/// The blocks a key acts on when `chosen` (ascending) are picked: each one with the
/// deeper list items that follow it, as its handle takes them.
pub fn with_subtrees(blocks: &[Block], chosen: &[usize]) -> Vec<usize> {
    let mut all = Vec::with_capacity(chosen.len());
    for &index in chosen {
        if index < blocks.len() && all.last().is_none_or(|&last| last < index) {
            all.extend(subtree(blocks, index));
        }
    }
    all
}

/// Where a key moves `moving` (ascending) one step up or down: the block
/// they go in front of, for `reordered`, and the attachment whose column
/// they stay in. A step passes what the reader sees as one thing: a list
/// item with its deeper items, an attachment with its column. Lines inside a
/// column step among its lines and leave it at its ends. `None` at the edge
/// of the note.
pub fn step(blocks: &[Block], rows: &[Row], moving: &[usize], down: bool) -> Option<(usize, Option<usize>)> {
    let (first, last) = (*moving.first()?, *moving.last()?);
    if last >= blocks.len() {
        return None;
    }
    let contiguous = last + 1 - first == moving.len();
    let level = if blocks[first].kind == Kind::Item { blocks[first].indent } else { 0 };
    let row_of = |index: usize| rows.iter().find(|row| row.media == index || row.side.contains(&index));
    // A column of text the moving lines are all in.
    let column = rows.iter().find(|row| {
        row.side.clone().next().is_some_and(|side| stacks(blocks[side].kind)) && moving.iter().all(|index| row.side.contains(index))
    });
    if down {
        let next = last + 1;
        if next >= blocks.len() {
            // Blocks picked apart still gather at the end.
            return (!contiguous).then_some((blocks.len(), None));
        }
        if let Some(row) = column {
            if row.side.contains(&next) {
                return Some((next + 1, Some(row.media)));
            }
            // The last line of several leaves the column and stays in place.
            if row.side.len() > moving.len() {
                return Some((next, None));
            }
        }
        let end = match row_of(next) {
            Some(row) => row.side.end.max(next + 1),
            None if blocks[next].kind == Kind::Item && blocks[next].indent < level => next + 1,
            None => subtree(blocks, next).end,
        };
        Some((end, None))
    } else {
        let Some(previous) = first.checked_sub(1) else {
            return (!contiguous).then_some((0, None));
        };
        if let Some(row) = column {
            if row.side.contains(&previous) {
                return Some((previous, Some(row.media)));
            }
        }
        let start = match row_of(previous) {
            Some(row) if !moving.contains(&row.media) => row.media,
            Some(_) => previous,
            None => {
                // The deeper items above belong to the item they follow.
                let mut start = previous;
                while start > 0 && blocks[start].kind == Kind::Item && blocks[start].indent > level && blocks[start - 1].kind == Kind::Item {
                    start -= 1;
                }
                start
            }
        };
        Some((start, None))
    }
}

/// The smallest replacement that turns `old` into `new`, on char boundaries.
pub fn edit_span<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let mut prefix = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let limit = old.len().min(new.len()) - prefix;
    let mut suffix = old.bytes().rev().zip(new.bytes().rev()).take(limit).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    (prefix..old.len() - suffix, &new[prefix..new.len() - suffix])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str, marks: &[(&str, Kind)]) -> Vec<Block> {
        let mut structures: Vec<_> = marks
            .iter()
            .map(|(needle, kind)| {
                let start = source.find(needle).unwrap();
                (start..start + needle.len(), *kind)
            })
            .collect();
        structures.sort_by_key(|(range, _)| range.start);
        blocks(source, &structures)
    }
    fn texts<'a>(source: &'a str, blocks: &[Block]) -> Vec<&'a str> {
        blocks.iter().map(|b| &source[b.bytes.clone()]).collect()
    }

    #[test]
    fn every_line_is_a_block_and_attachments_keep_one_separator() {
        let source = "제목\n\n![그림](a.png)\n\n옆 글\n| a |\n| - |\n| 1 |\n\n\n```rs\nlet a = 1;\n\n```\n끝";
        let blocks = parse(source, &[
            ("![그림](a.png)", Kind::Image),
            ("| a |\n| - |\n| 1 |\n", Kind::Table),
            ("```rs\nlet a = 1;\n\n```\n", Kind::Code),
        ]);
        assert_eq!(texts(source, &blocks), [
            "제목\n", "\n", "![그림](a.png)\n\n", "옆 글\n", "| a |\n| - |\n| 1 |\n\n", "\n",
            "```rs\nlet a = 1;\n\n```\n", "끝",
        ]);
        assert_eq!(
            blocks.iter().map(|b| b.kind).collect::<Vec<_>>(),
            [Kind::Text, Kind::Blank, Kind::Image, Kind::Text, Kind::Table, Kind::Blank, Kind::Code, Kind::Text]
        );
        assert_eq!(blocks.iter().map(|b| b.bytes.len()).sum::<usize>(), source.len());
        assert_eq!(block_at(&blocks, source.find("옆").unwrap()), Some(3));
        assert_eq!(block_at(&blocks, source.len()), Some(7));
    }

    #[test]
    fn quote_gaps_and_disjoint_picks_keep_document_order() {
        let source = "> 하나\r\n\r\n아래\r\n\r\n> 둘\r\n\r\n끝";
        let mut note = parse(source, &[]);
        let gaps = [note[1].bytes.clone(), note[5].bytes.clone()];
        join_gaps(&mut note, &gaps);
        assert_eq!(texts(source, &note), ["> 하나\r\n\r\n", "아래\r\n", "\r\n", "> 둘\r\n\r\n", "끝"]);
        assert_eq!(order(7, &[1, 3, 4, 6], Some(3)), (vec![0, 2, 1, 3, 4, 6, 5], 2..6));
        assert_eq!(order(7, &[1, 3, 4, 6], None), (vec![0, 2, 5], 0..0));
        let list = parse("- 본문\n  - 하나\n    - 둘\n- 다음\n끝\n", &[]);
        assert_eq!(span(&list, 1, 0), 0..3);
        assert_eq!(with_subtrees(&list, &[0, 1, 2, 4]), [0, 1, 2, 4]);
    }

    #[test]
    fn a_quote_keeps_the_hidden_blank_line_under_it() {
        let source = "> 인용\n\n다음\n\n끝";
        let mut blocks = parse(source, &[]);
        // The second blank line is the writer's: it is no gap.
        join_gaps(&mut blocks, &[9..10]);
        assert_eq!(texts(source, &blocks), ["> 인용\n\n", "다음\n", "\n", "끝"]);
        assert_eq!(blocks[0].kind, Kind::Text);
        // The quote moves and goes with that line, so what follows it
        // is not read as more of the quote.
        assert_eq!(reordered(source, &blocks, &[0], Some(4)).unwrap().0, "다음\n\n끝\n> 인용\n");
        assert_eq!(reordered(source, &blocks, &[1, 2, 3], None).unwrap().0, "> 인용\n");
        assert_eq!(reordered(source, &blocks, &[1], Some(0)).unwrap().0, "다음\n> 인용\n\n\n끝");
        assert_eq!(reordered(source, &blocks, &[0], None).unwrap().0, "다음\n\n끝");
        // A quote without that line gets one where a block comes to stand
        // under it; the line that was put there by hand stays as it is.
        let source = "> 인용\n바로 아래\n끝\n> 마지막";
        let blocks = parse(source, &[]);
        assert_eq!(reordered(source, &blocks, &[2], Some(4)).unwrap().0, "> 인용\n바로 아래\n> 마지막\n\n끝\n");
        assert_eq!(reordered(source, &blocks, &[1], None).unwrap().0, "> 인용\n\n끝\n> 마지막");
        assert_eq!(reordered(source, &blocks, &[3], Some(0)).unwrap().0, "> 마지막\n> 인용\n바로 아래\n끝\n");
        // An empty line that comes to stand under such a quote stays a row:
        // right under it, it would be the hidden line that ends the quote.
        let source = "> 인용\n바로 아래\n\n끝\n";
        let blocks = parse(source, &[]);
        assert_eq!(reordered(source, &blocks, &[1], Some(4)).unwrap().0, "> 인용\n\n\n끝\n바로 아래\n");
        assert_eq!(reordered(source, &blocks, &[1], None).unwrap().0, "> 인용\n\n\n끝\n");
    }

    /// The note after one key step of `moving`, or `None` when nothing moves.
    fn stepped(source: &str, blocks: &[Block], rows: &[Row], moving: &[usize], down: bool) -> Option<String> {
        let (target, _) = step(blocks, rows, moving, down)?;
        reordered(source, blocks, moving, Some(target)).map(|(result, _)| result)
    }

    #[test]
    fn a_key_step_passes_one_line_or_one_list_item_with_its_items() {
        let source = "가\n나\n다\n";
        let blocks = parse(source, &[]);
        assert_eq!(stepped(source, &blocks, &[], &[1], false).unwrap(), "나\n가\n다\n");
        assert_eq!(stepped(source, &blocks, &[], &[1], true).unwrap(), "가\n다\n나\n");
        assert_eq!(stepped(source, &blocks, &[], &[0, 1], true).unwrap(), "다\n가\n나\n");
        assert!(stepped(source, &blocks, &[], &[0], false).is_none() && stepped(source, &blocks, &[], &[2], true).is_none(), "the edges of the note");
        // Blocks picked apart gather where the step takes the first or last.
        assert_eq!(stepped(source, &blocks, &[], &[0, 2], false).unwrap(), "가\n다\n나\n");
        assert_eq!(stepped(source, &blocks, &[], &[0, 2], true).unwrap(), "나\n가\n다\n");
        // An item passes the item above with everything under it, and the
        // other way round; a line of text passes a whole item too.
        let source = "- 가\n  - 가1\n  - 가2\n- 나\n끝\n";
        let blocks = parse(source, &[]);
        assert_eq!(stepped(source, &blocks, &[], &[3], false).unwrap(), "- 나\n- 가\n  - 가1\n  - 가2\n끝\n");
        assert_eq!(stepped(source, &blocks, &[], &with_subtrees(&blocks, &[0]), true).unwrap(), "- 나\n- 가\n  - 가1\n  - 가2\n끝\n");
        assert_eq!(stepped(source, &blocks, &[], &[4], false).unwrap(), "- 가\n  - 가1\n  - 가2\n끝\n- 나\n");
        // Deeper items step among themselves, and out of their item one line at a time.
        assert_eq!(stepped(source, &blocks, &[], &[2], false).unwrap(), "- 가\n  - 가2\n  - 가1\n- 나\n끝\n");
        assert_eq!(stepped(source, &blocks, &[], &[2], true).unwrap(), "- 가\n  - 가1\n- 나\n  - 가2\n끝\n");
        assert_eq!(stepped(source, &blocks, &[], &[1], false).unwrap(), "  - 가1\n- 가\n  - 가2\n- 나\n끝\n");
        assert_eq!(with_subtrees(&blocks, &[0, 3]), [0, 1, 2, 3]);
    }

    #[test]
    fn a_key_step_passes_an_attachment_with_its_column() {
        // 위 / 그림 / 하나 / 둘 / 셋 / 아래: the picture holds two lines.
        let source = "위\n![a](a.png)\n\n하나\n둘\n셋\n아래\n";
        let blocks = parse(source, &[("![a](a.png)", Kind::Image)]);
        let rows = rows(&blocks, |i| (i == 1).then_some((Placement::Left, 2)));
        assert_eq!(rows[0].side, 2..4);
        let texts = |source: &str| source.lines().filter(|line| !line.is_empty()).map(|line| line.chars().next().unwrap()).collect::<String>();
        // A line below the row passes the whole row.
        let (target, joining) = step(&blocks, &rows, &[4], false).unwrap();
        assert_eq!((target, joining), (1, None));
        assert_eq!(texts(&reordered(source, &blocks, &[4], Some(target)).unwrap().0), "위셋!하둘아");
        assert_eq!(step(&blocks, &rows, &[0], true).unwrap(), (4, None));
        // Lines of the column step among themselves and stay in it.
        assert_eq!(step(&blocks, &rows, &[3], false).unwrap(), (2, Some(1)));
        assert_eq!(step(&blocks, &rows, &[2], true).unwrap(), (4, Some(1)));
        // At its ends they leave it: above the picture, or in place below the row.
        assert_eq!(step(&blocks, &rows, &[2], false).unwrap(), (1, None));
        assert_eq!(step(&blocks, &rows, &[3], true).unwrap(), (4, None));
        // The whole column steps past the block below the row.
        assert_eq!(step(&blocks, &rows, &[2, 3], true).unwrap(), (5, None));
        // The picture steps past its own column.
        assert_eq!(step(&blocks, &rows, &[1], true).unwrap(), (4, None));
        assert_eq!(step(&blocks, &rows, &[1], false).unwrap(), (0, None));
    }

    #[test]
    fn crlf_and_missing_final_newline_keep_exact_ranges() {
        let source = "가\r\n![그림](a.png)\r\n\r\n나";
        let blocks = parse(source, &[("![그림](a.png)", Kind::Image)]);
        assert_eq!(texts(source, &blocks), ["가\r\n", "![그림](a.png)\r\n\r\n", "나"]);
        let alone = "![그림](a.png)";
        assert_eq!(texts(alone, &parse(alone, &[(alone, Kind::Image)])), [alone]);
    }

    #[test]
    fn list_items_carry_deeper_items() {
        let source = "- 가\n  - 나\n    1. 다\n- 라\n본문\n";
        let blocks = parse(source, &[]);
        assert_eq!(blocks.iter().map(|b| (b.kind, b.indent)).collect::<Vec<_>>(), [
            (Kind::Item, 0), (Kind::Item, 2), (Kind::Item, 4), (Kind::Item, 0), (Kind::Text, 0),
        ]);
        assert_eq!(subtree(&blocks, 0), 0..3);
        assert_eq!(subtree(&blocks, 1), 1..3);
        assert_eq!(subtree(&blocks, 3), 3..4);
        assert_eq!(subtree(&blocks, 4), 4..5);
    }

    #[test]
    fn a_placed_attachment_without_a_count_takes_exactly_one_side_block() {
        let source = "![a](a.png)\n\n옆\n아래\n![b](b.png)\n\n---\n![c](c.png)\n\n![d](d.png)\n\n뒤\n![e](e.png)\n";
        let blocks = parse(source, &[
            ("![a](a.png)", Kind::Image), ("![b](b.png)", Kind::Image), ("---", Kind::Rule),
            ("![c](c.png)", Kind::Image), ("![d](d.png)", Kind::Image), ("![e](e.png)", Kind::Image),
        ]);
        let placements = [Placement::Left, Placement::Right, Placement::Left, Placement::Left, Placement::Left];
        let rows = rows(&blocks, |i| {
            (blocks[i].kind == Kind::Image).then(|| {
                (placements[blocks[..i].iter().filter(|b| b.kind == Kind::Image).count()], 1)
            })
        });
        assert_eq!(rows, [
            // The note written before columns stacked: one side block, the rest below.
            Row { media: 0, side: 1..2, placement: Placement::Left },
            // A rule cannot sit beside an attachment.
            Row { media: 3, side: 4..4, placement: Placement::Right },
            // The second image is the first one's side block and starts no row.
            Row { media: 5, side: 6..7, placement: Placement::Left },
            // Nothing follows the last attachment.
            Row { media: 8, side: 9..9, placement: Placement::Left },
        ]);
        let full = super::rows(&blocks, |i| (i == 0).then_some((Placement::Full, 3)));
        assert_eq!(full, [Row { media: 0, side: 1..1, placement: Placement::Full }]);
    }

    const STACK: &str = "![a](a.png)\n\n옆1\n\n- 옆3\n아래\n```\n코드\n```\n끝\n";
    fn stack(count: usize) -> (Vec<Block>, Vec<Row>) {
        let blocks = parse(STACK, &[("![a](a.png)", Kind::Image), ("```\n코드\n```\n", Kind::Code)]);
        let rows = rows(&blocks, |i| (i == 0).then_some((Placement::Left, count)));
        (blocks, rows)
    }

    #[test]
    fn a_column_stacks_the_counted_lines_of_text_and_nothing_else() {
        // Paragraphs, blank lines and list items stack; the line after them stays below.
        assert_eq!(stack(3).1, [Row { media: 0, side: 1..4, placement: Placement::Left }]);
        // A count beyond the text ends at the first block that is not a line of text.
        assert_eq!(stack(9).1, [Row { media: 0, side: 1..5, placement: Placement::Left }]);
        // A code block, table or image is a column on its own, whatever the count.
        let source = "![a](a.png)\n\n```\n코드\n```\n아래\n";
        let blocks = parse(source, &[("![a](a.png)", Kind::Image), ("```\n코드\n```\n", Kind::Code)]);
        assert_eq!(
            rows(&blocks, |i| (i == 0).then_some((Placement::Right, 4))),
            [Row { media: 0, side: 1..2, placement: Placement::Right }]
        );
    }

    #[test]
    fn text_edits_keep_a_column_to_its_own_lines() {
        let (blocks, rows) = stack(3);
        let at = |needle: &str| STACK.find(needle).unwrap();
        let marks = [("![a](a.png)", Kind::Image), ("```\n코드\n```\n", Kind::Code)];
        let after = |source: &str, range: Range<usize>, text: &str, full: bool| {
            let blocks = parse(source, &marks[..1 + usize::from(source.contains("```"))]);
            let rows = super::rows(&blocks, |i| (i == 0).then_some((Placement::Left, 3)));
            side_after_edit(source, &blocks, &rows, &Change { range, text, caret: None }, |changed| parse(changed, &marks[..1 + usize::from(changed.contains("```"))]), |_| full)
        };
        let count = |edit: Range<usize>, text: &str| after(STACK, edit, text, false);
        let end = at("- 옆3") + "- 옆3".len();
        // Enter at the end of the column's last line: the new line stays beside.
        assert_eq!(count(end..end, "\n"), Some((0, 4)));
        // Once the column reaches the bottom of its attachment, that line starts below it.
        assert_eq!(after(STACK, end..end, "\n", true), Some((0, 3)));
        // A full column still keeps a line split above its last one.
        let first = at("옆1") + "옆1".len();
        assert_eq!(after(STACK, first..first, "\n", true), Some((0, 4)));
        // Enter in front of the first side line moves the whole column down a line.
        assert_eq!(count(at("옆1")..at("옆1"), "\n"), Some((0, 4)));
        // Joining two side lines takes one out of the column.
        assert_eq!(count(first..first + 1, ""), Some((0, 2)));
        // The line below joined to the last side line is that side line.
        assert_eq!(count(end..end + 1, ""), Some((0, 3)));
        // A selection from the column into the text below leaves its first line.
        assert_eq!(count(first..at("아래") + 3, ""), Some((0, 1)));
        assert_eq!(count(at("옆1")..at("아래") + 3, "가\n나\n"), Some((0, 2)));
        // Pasted lines stay in the column they were pasted into.
        assert_eq!(count(first..first, " 가\n나\n다"), Some((0, 5)));
        // Text below the row, and the attachment's own lines, are not the column's.
        assert_eq!(count(at("아래")..at("아래"), "\n"), None);
        assert_eq!(count(0..0, "\n"), None);
        // A column that ends the note without a line break grows at its end.
        let open = "![a](a.png)\n\n옆1";
        assert_eq!(after(open, open.len()..open.len(), "\n", false), Some((0, 2)));
        assert_eq!(after(open, open.len() - 1..open.len() - 1, "\n", false), Some((0, 2)));
    }

    /// A quote and the hidden blank line under it are one block of a column,
    /// whatever makes or unmakes them: the count follows the blocks.
    #[test]
    fn a_quote_in_a_column_counts_once_with_its_hidden_line() {
        let image = "![a](a.png)\n\n";
        let count = |body: &str, beside: usize, range: Range<usize>, text: &str, caret: Option<usize>, full: bool| {
            let source = format!("{image}{body}");
            let structure = |source: &str| {
                let mut blocks = parse(source, &[("![a](a.png)", Kind::Image)]);
                // As the editor finds them: the blank line under a quote line, unless it ends the note.
                let mut gaps = Vec::new();
                for (index, block) in blocks.iter().enumerate() {
                    let quote = block.kind == Kind::Text && source[block.bytes.clone()].starts_with("> ");
                    if let Some(under) = blocks.get(index + 1).filter(|under| quote && under.kind == Kind::Blank && under.bytes.end < source.len()) {
                        gaps.push(under.bytes.clone());
                    }
                }
                join_gaps(&mut blocks, &gaps);
                blocks
            };
            let blocks = structure(&source);
            let rows = rows(&blocks, |i| (i == 0).then_some((Placement::Left, beside)));
            let shifted = |at: usize| at + image.len();
            let change = Change { range: shifted(range.start)..shifted(range.end), text, caret: caret.map(shifted) };
            side_after_edit(&source, &blocks, &rows, &change, structure, |_| full).map(|(_, count)| count)
        };
        let quote = "> 인용".len();
        // Enter at the end of a quote puts in the blank line that ends it and
        // the line to write on: one block more, and the text below stays below.
        assert_eq!(count("> 인용\n아래\n", 1, quote..quote, "\n\n", Some(quote), false), Some(2));
        assert_eq!(count("> 인용\n아래\n", 1, quote..quote, "\n\n", Some(quote), true), Some(1));
        // With that blank line there already, the line break goes behind it:
        // behind the column, when the quote is its last line.
        let behind = "> 인용\n\n".len();
        assert_eq!(count("> 인용\n\n아래\n", 1, behind..behind, "\n", Some(quote), false), Some(2));
        assert_eq!(count("> 인용\n\n아래\n", 1, behind..behind, "\n", Some(quote), true), Some(1));
        assert_eq!(count("> 인용\n", 1, "> 인용\n".len().."> 인용\n".len(), "\n", Some(quote), false), Some(2));
        // The same line break from a caret on the line below is that line's.
        assert_eq!(count("> 인용\n\n아래\n", 1, behind..behind, "\n", Some(behind), false), None);
        // Lines under the quote: Enter after them counts blocks, not line breaks.
        let next = "> 인용\n\n다음".len();
        assert_eq!(count("> 인용\n\n다음\n아래\n", 2, next..next, "\n", Some(next), false), Some(3));
        // Backspace on the line under the quote takes both line breaks.
        assert_eq!(count("> 인용\n\n다음\n아래\n", 2, quote..behind, "", Some(behind), false), Some(1));
        assert_eq!(count("옆\n> 인용\n\n아래\n", 2, "옆\n".len() + quote.."옆\n".len() + behind, "", None, false), Some(2));
        // A line that becomes a quote hides the blank line under it, and one
        // that stops being a quote shows it again: a line less, a line more.
        assert_eq!(count("옆\n인용\n\n아래\n", 3, "옆\n".len().."옆\n".len(), "> ", None, false), Some(2));
        assert_eq!(count("옆\n> 인용\n\n아래\n", 2, "옆\n".len().."옆\n> ".len(), "", None, false), Some(3));
        // Below the column that blank line was no line of it, and is none now.
        assert_eq!(count("옆\n인용\n\n아래\n", 2, "옆\n".len().."옆\n".len(), "> ", None, false), Some(2));
        // Text written on the row under the quote that ends the note gets the
        // blank line that ends the quote in front of it.
        let row = "> 인용\n".len();
        assert_eq!(count("> 인용\n\n", 2, row..row, "\n새 글", Some(row), false), Some(2));
    }

    #[test]
    fn only_line_breaks_and_quotes_regroup_lines() {
        assert!(regroups("", "가나\n", 1..1, "\n") && regroups("", "가\n", 3..4, ""));
        assert!(!regroups("> 위\n", "가나\n", 3..3, "다") && !regroups("", "> 가\n", 5..5, "나"));
        // The mark of a quote written or taken away, with or without an indent.
        assert!(regroups("", ">가\n", 1..1, " ") && regroups("", "  > 가\n", 2..4, "") && regroups("", "> 가\n", 1..2, ""));
        assert!(!regroups("", "가\n", 0..0, ">") && !regroups("", "가 > 나\n", 4..6, ""));
        // The line under a quote that is emptied is the blank line under it.
        assert!(regroups("> 위\n", "가\n", 0..3, "") && regroups("> 위\n", "\n", 0..0, "가") && !regroups("위\n", "가\n", 0..3, ""));
    }

    #[test]
    fn block_moves_keep_each_column_to_the_blocks_it_had() {
        let (blocks, rows) = stack(3);
        // [그림, 옆1, 빈 줄, - 옆3, 아래, 코드, 끝]
        // A side block that leaves, by a move or a deletion, takes its place in the column along.
        assert_eq!(side_counts(&blocks, &rows, &[2], Some(7), None), [(0, 2)]);
        assert_eq!(side_counts(&blocks, &rows, &[1, 2], None, None), [(0, 1)]);
        // Deleting the whole column leaves the one block that then follows.
        assert_eq!(side_counts(&blocks, &rows, &[1, 2, 3], None, None), [(0, 1)]);
        // A move inside the column and a move below the row change no count.
        assert!(side_counts(&blocks, &rows, &[3], Some(1), Some(0)).is_empty());
        assert!(side_counts(&blocks, &rows, &[6], Some(4), None).is_empty());
        // A block dropped into the column joins it; dropped at the same place below the row it does not.
        assert_eq!(side_counts(&blocks, &rows, &[6], Some(4), Some(0)), [(0, 4)]);
        assert_eq!(side_counts(&blocks, &rows, &[4, 6], Some(2), Some(0)), [(0, 5)]);
        // A code block dropped into a column of text ends the column in front of it.
        assert_eq!(side_counts(&blocks, &rows, &[5], Some(2), Some(0)), [(0, 1)]);
        // The attachment moved away alone starts over with one side block.
        assert_eq!(side_counts(&blocks, &rows, &[0], Some(7), None), [(0, 1)]);
        // Moved with its column, it keeps it.
        assert!(side_counts(&blocks, &rows, &[0, 1, 2, 3], Some(7), None).is_empty());
    }

    fn apply(source: &str, blocks: &[Block], moving: &[usize], target: Option<usize>) -> (String, String) {
        let (result, moved) = reordered(source, blocks, moving, target).unwrap();
        let (span, replacement) = edit_span(source, &result);
        let mut patched = source.to_owned();
        patched.replace_range(span, replacement);
        assert_eq!(patched, result, "the minimal edit reproduces the reordered source");
        let landed = result[moved].to_owned();
        (result, landed)
    }

    #[test]
    fn moves_keep_every_byte_and_report_the_landing_range() {
        let source = "가\n나\n다\n라";
        let blocks = parse(source, &[]);
        assert_eq!(apply(source, &blocks, &[2], Some(0)), ("다\n가\n나\n라".into(), "다\n".into()));
        // The last line gains the newline it needs once it is no longer last.
        assert_eq!(apply(source, &blocks, &[3], Some(1)), ("가\n라\n나\n다\n".into(), "라\n".into()));
        assert_eq!(apply(source, &blocks, &[0, 1], Some(4)), ("다\n라\n가\n나\n".into(), "가\n나\n".into()));
        assert_eq!(apply(source, &blocks, &[1, 2], None).0, "가\n라");
        // Dropping a block where it already is changes nothing.
        assert!(reordered(source, &blocks, &[1], Some(1)).is_none());
        assert!(reordered(source, &blocks, &[1], Some(2)).is_none());
        assert!(reordered(source, &blocks, &[], Some(0)).is_none());
        assert!(reordered(source, &blocks, &[9], Some(0)).is_none());
    }

    #[test]
    fn moves_protect_tables_and_rules() {
        let source = "| a |\n| - |\n| 1 |";
        let table = format!("앞\n{source}");
        let blocks = parse(&table, &[(source, Kind::Table)]);
        // A table that leaves the end of the note needs its blank separator.
        assert_eq!(apply(&table, &blocks, &[1], Some(0)).0, format!("{source}\n\n앞\n"));
        let rule = "글\n\n---\n위\n";
        let blocks = parse(rule, &[("---", Kind::Rule)]);
        // A rule stays a rule under a text line, so no separator is added.
        assert_eq!(apply(rule, &blocks, &[3], Some(2)).0, "글\n\n위\n---\n");
        let crlf = "가\r\n나";
        assert_eq!(apply(crlf, &parse(crlf, &[]), &[1], Some(0)).0, "나\r\n가\r\n");
    }

    #[test]
    fn edit_span_respects_multibyte_boundaries() {
        assert_eq!(edit_span("한글", "한국"), (3..6, "국"));
        assert_eq!(edit_span("가나다", "가다"), (3..6, ""));
        assert_eq!(edit_span("aa", "aaa"), (2..2, "a"));
        assert_eq!(edit_span("같음", "같음"), (6..6, ""));
    }
}
