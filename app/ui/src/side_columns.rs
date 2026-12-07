// The column of side blocks beside a placed attachment. The attachment stores
// how many of the blocks after it sit beside it (`beside`, one when absent),
// so a note written before columns stacked opens as it was. Block moves set
// the count themselves; this keeps it true while the writer types.

thread_local! {
    /// The count a text change under way leaves to write once it is over.
    static SIDE_PLAN: RefCell<Option<SidePlan>> = const { RefCell::new(None) };
    /// How many edits that set the side counts themselves are under way.
    static SIDE_COUNTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

struct SidePlan {
    text: Weak<NSTextView>,
    /// Start byte of the attachment's block. The change is behind it.
    media: usize,
    count: usize,
    /// UTF-16 length of the note once the change is made.
    length: usize,
    changed: bool,
}

/// While this lives, a change to the note brings the side counts it needs:
/// a block move, a placement, a count being written.
struct SideCounted;
impl SideCounted {
    fn begin() -> Self {
        SIDE_COUNTED.with(|edits| edits.set(edits.get() + 1));
        Self
    }
    fn active() -> bool {
        SIDE_COUNTED.with(|edits| edits.get() > 0)
    }
}
impl Drop for SideCounted {
    fn drop(&mut self) {
        SIDE_COUNTED.with(|edits| edits.set(edits.get().saturating_sub(1)));
    }
}

/// Where an attachment's side count is written and what goes there. One side
/// block is what a placed attachment has without the key, so one removes it.
fn beside_markup(source: &str, block: &note_blocks::Block, count: usize) -> Option<(Range<usize>, String)> {
    match block.kind {
        note_blocks::Kind::Image => {
            let link = image_edit::markdown::images(source).into_iter().find(|i| block.bytes.contains(&i.bytes.start))?;
            let raw = &source[link.bytes.clone()];
            let metadata = raw.rfind("stology:")?;
            let written = if count > 1 { format!(";beside={count}") } else { String::new() };
            let at = |offset: usize| link.bytes.start + metadata + offset;
            match raw[metadata..].find(";beside=") {
                Some(key) => {
                    let digits = raw[metadata + key + 8..].bytes().take_while(u8::is_ascii_digit).count();
                    Some((at(key)..at(key + 8 + digits), written))
                }
                None => {
                    let wrap = raw[metadata..].find("wrap=1")? + 6;
                    Some((at(wrap)..at(wrap), written))
                }
            }
        }
        note_blocks::Kind::Table => {
            let table = table_previews(source).into_iter().find(|t| block.bytes.contains(&t.bytes.start))?;
            Some(table_marker(&table, |layout| {
                let Some(values) = layout.as_object_mut() else { return };
                values.remove("beside");
                if count > 1 {
                    values.insert("beside".into(), count.into());
                }
            }))
        }
        _ => None,
    }
}

/// The note with another side count for one attachment block, or `None` when
/// it already says so.
fn with_beside(source: &str, block: &note_blocks::Block, count: usize) -> Option<String> {
    let (range, markup) = beside_markup(source, block, count)?;
    if source[range.clone()] == markup {
        return None;
    }
    let mut result = source.to_owned();
    result.replace_range(range, &markup);
    Some(result)
}

/// The note with the side counts a block move leaves (see
/// `note_blocks::side_counts`), and its blocks: only the attachments' own
/// markup changes length, so the block indices hold. `None` when no count
/// changes.
fn recounted(
    source: &str,
    note: &[note_blocks::Block],
    rows: &[note_blocks::Row],
    moving: &[usize],
    target: Option<usize>,
    joining: Option<usize>,
) -> Option<(String, Vec<note_blocks::Block>)> {
    if moving.iter().any(|i| *i >= note.len()) || target.is_some_and(|t| t > note.len()) {
        return None;
    }
    let mut counts = note_blocks::side_counts(note, rows, moving, target, joining);
    // The last attachment first, so the blocks before it keep their bytes.
    counts.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let mut counted = None;
    for (media, count) in counts {
        if let Some(result) = with_beside(counted.as_deref().unwrap_or(source), &note[media], count) {
            counted = Some(result);
        }
    }
    let counted = counted?;
    let blocks = note_structure(&counted);
    (blocks.len() == note.len()).then_some((counted, blocks))
}

/// The same move as `note_blocks::reordered`, with the side counts it changes.
/// `joining` is the attachment whose column the blocks were dropped into.
fn moved_blocks(
    source: &str,
    note: &[note_blocks::Block],
    rows: &[note_blocks::Row],
    moving: &[usize],
    target: Option<usize>,
    joining: Option<usize>,
) -> Option<(String, Range<usize>)> {
    let Some((counted, blocks)) = recounted(source, note, rows, moving, target, joining) else {
        return note_blocks::reordered(source, note, moving, target);
    };
    note_blocks::reordered(&counted, &blocks, moving, target).or_else(|| {
        // The blocks are where they were and only joined or left a column.
        let range = blocks[*moving.first()?].bytes.start..blocks[*moving.last()?].bytes.end;
        Some((counted, range))
    })
}

impl MarkdownEditor {
    /// A column that reaches the bottom of its attachment: half a line more
    /// would hang below it.
    unsafe fn side_column_full(&self, row: &note_blocks::Row) -> bool {
        if self.raw() || row.side.is_empty() {
            return false;
        }
        let (_, boxes) = self.measured_blocks();
        let outline = |index: usize| boxes.get(index).copied().flatten().map(|b| b.rect.origin.y + b.rect.size.height);
        match (outline(row.media), outline(row.side.end - 1)) {
            (Some(media), Some(text)) => text + NOTE_ROW_PITCH / 2.0 > media,
            _ => false,
        }
    }

    /// Before a change to the text: when it adds or removes blocks inside a
    /// column of side text, note the count the attachment has to carry
    /// afterwards. It is written once the action that makes the change is
    /// over (`settle_side_count`), because the count stands before the
    /// change and writing it moves every offset the action still holds.
    unsafe fn plan_side_count(&self, ranges: Option<&objc2_foundation::NSArray<objc2_foundation::NSValue>>, texts: Option<&objc2_foundation::NSArray<NSString>>) {
        SIDE_PLAN.with(|plan| plan.borrow_mut().take());
        let (Some(ranges), Some(texts)) = (ranges, texts) else { return };
        if SideCounted::active() || !self.isEditable() || ranges.count() != 1 || texts.count() != 1 {
            return;
        }
        if self.undoManager().is_some_and(|undo| undo.isUndoing() || undo.isRedoing()) {
            return;
        }
        let range = ranges.objectAtIndex(0).rangeValue();
        let text = texts.objectAtIndex(0).to_string();
        let whole = self.string();
        if range.location.saturating_add(range.length) > whole.length() {
            return;
        }
        // Only a change that makes other blocks of the lines can change how
        // many of them a column holds. The line it is in tells.
        let line = whole.lineRangeForRange(range);
        let lines = whole.substringWithRange(line).to_string();
        let above = if line.location == 0 { String::new() } else { whole.substringWithRange(whole.lineRangeForRange(NSRange::new(line.location - 1, 0))).to_string() };
        let within = byte_for_utf16(&lines, range.location - line.location)..byte_for_utf16(&lines, range.location + range.length - line.location);
        if !note_blocks::regroups(&above, &lines, within, &text) {
            return;
        }
        let source = whole.to_string();
        let (note, rows) = note_rows(&source);
        let selection: NSRange = msg_send![self, selectedRange];
        let change = note_blocks::Change {
            range: byte_for_utf16(&source, range.location)..byte_for_utf16(&source, range.location + range.length),
            text: &text,
            caret: (selection.length == 0).then(|| byte_for_utf16(&source, selection.location)),
        };
        let Some((media, count)) = note_blocks::side_after_edit(&source, &note, &rows, &change, note_structure, |row| self.side_column_full(row)) else {
            return;
        };
        let text_view: &NSTextView = self;
        SIDE_PLAN.with(|plan| *plan.borrow_mut() = Some(SidePlan {
            text: Weak::new(text_view),
            media: note[media].bytes.start,
            count,
            length: whole.length() - range.length + text.encode_utf16().count(),
            changed: false,
        }));
    }

    /// Enter on the empty last line of a column leaves the column, the way
    /// it ends a list: the line is the first one below the row from then on.
    /// When it is the column's only line it stays, empty, and writing goes on
    /// below the row.
    unsafe fn leave_side_column(&self) -> bool {
        let marked: bool = msg_send![self, hasMarkedText];
        let selection: NSRange = msg_send![self, selectedRange];
        if marked || selection.length != 0 || !self.isEditable() || self.raw() {
            return false;
        }
        let source = self.string().to_string();
        let caret = byte_for_utf16(&source, selection.location);
        let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        let end = source[caret..].find('\n').map_or(source.len(), |n| caret + n);
        if !source[start..end].trim().is_empty() {
            return false;
        }
        let (note, rows) = note_rows(&source);
        let Some(index) = note.iter().position(|block| block.bytes.start == start && block.kind == note_blocks::Kind::Blank) else {
            return false;
        };
        let Some(row) = rows.iter().find(|row| row.side.contains(&index) && row.side.end == index + 1) else {
            return false;
        };
        let alone = row.side.len() == 1;
        let counted = with_beside(&source, &note[row.media], (row.side.len() - 1).max(1));
        // The count stands before the caret, so the caret moves with it.
        let moved = |byte: usize| counted.as_ref().map_or(byte, |result| byte + result.len() - source.len());
        let mut caret = moved(caret);
        let mut result = counted.clone().unwrap_or_else(|| source.clone());
        if alone {
            let ending = if source.contains("\r\n") { "\r\n" } else { "\n" };
            let line = moved(end);
            // The new line goes behind the line break that ends the side line.
            let after = line + if result[line..].starts_with("\r\n") { 2 } else { usize::from(result[line..].starts_with('\n')) };
            result.insert_str(after, ending);
            caret = if after == line { line + ending.len() } else { after };
        }
        commit_source(self, &result, Some(caret.min(result.len())))
    }
}

/// A change that was turned down leaves no count to write. One the editor
/// made in its place has planned its own and is marked as made.
fn drop_unmade_side_plan() {
    SIDE_PLAN.with(|plan| {
        let mut plan = plan.borrow_mut();
        if plan.as_ref().is_some_and(|plan| !plan.changed) {
            plan.take();
        }
    });
}

/// The outermost editor action is over and the text it changed is in place:
/// write the count it planned. A count never exceeds the lines of text that
/// follow the attachment, so a block that cannot stack ends the column for good.
unsafe fn settle_side_count() {
    let Some(plan) = SIDE_PLAN.with(|plan| plan.borrow_mut().take()) else { return };
    let Some(text) = plan.text.load() else { return };
    let marked: bool = msg_send![&*text, hasMarkedText];
    if marked || !text.isEditable() || text.string().length() != plan.length {
        return;
    }
    let source = text.string().to_string();
    let note = note_structure(&source);
    let Some(index) = note.iter().position(|block| block.bytes.start == plan.media && is_attachment(block)) else {
        return;
    };
    let room = note_blocks::column_room(&note, index);
    // The line Enter opens at the very end of the note is no block until
    // something is written on it, and TextKit hangs it below the row. With a
    // line break of its own it is the column's next line, caret and all.
    let selection: NSRange = msg_send![&*text, selectedRange];
    let open = plan.count > room
        && room > 0
        && index + 1 + room == note.len()
        && source.ends_with('\n')
        && caret_ends_note(plan.length, selection);
    let count = if open { room + 1 } else { plan.count.min(room).max(1) };
    let counted = with_beside(&source, &note[index], count);
    if open {
        let ending = if source.contains("\r\n") { "\r\n" } else { "\n" };
        let mut result = counted.unwrap_or(source);
        result.push_str(ending);
        replace_document(&text, &result);
        text.setSelectedRange(NSRange::new(text.string().length() - ending.len(), 0));
    } else if let Some(result) = counted {
        replace_document(&text, &result);
    }
}
