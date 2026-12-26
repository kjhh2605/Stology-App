// Block selection and block moves from the keyboard. The pointer's half is in
// block_handles.rs; both keep the selection in `selected_blocks`.
//
// The keys are the ones block editors have taught: Escape selects the block
// the caret is in, the arrows step from block to block, Shift grows the
// selection, ⌘⇧↑/↓ move blocks, Enter goes back to writing. Selected blocks
// are a selection like any other: what is typed or pasted takes their place.

/// Pasteboard type that marks the copied string as whole blocks of a note.
pub(crate) const NOTE_BLOCKS_TYPE: &str = "app.stology.note-blocks";

/// `code` as one fenced code block, with a fence longer than any run of
/// backticks inside it.
pub(crate) fn fenced_code(info: &str, code: &str) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let newline = if code.is_empty() || code.ends_with('\n') { "" } else { "\n" };
    format!("{fence}{}\n{code}{newline}{fence}\n", info.trim())
}

/// Whether `plain`, the clipboard's ordinary text, belongs with `blocks`,
/// its note blocks. Blocks copied from a note carry the same text; a code
/// block copied from a chat answer carries only the code inside its fence.
fn blocks_match_text(blocks: &str, plain: &str) -> bool {
    if blocks == plain {
        return true;
    }
    let Some((open, rest)) = blocks.split_once('\n') else { return false };
    let fence = open.len() - open.trim_start_matches('`').len();
    if fence < 3 {
        return false;
    }
    let Some(code) = rest.strip_suffix('\n').unwrap_or(rest).strip_suffix(&open[..fence]) else { return false };
    code == plain || code.strip_suffix('\n') == Some(plain)
}

/// The text of the blocks at `indices` (ascending), one range for each run
/// of neighbours, without the line break that ends it.
fn block_text_ranges(source: &str, note: &[note_blocks::Block], indices: &[usize]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut previous = None;
    for index in indices {
        let bytes = &note[*index].bytes;
        let end = bytes.start + source[bytes.clone()].trim_end_matches(['\r', '\n']).len();
        match ranges.last_mut().filter(|_| previous.is_some_and(|before| before + 1 == *index)) {
            Some(run) => run.end = end,
            None => ranges.push(bytes.start..end),
        }
        previous = Some(*index);
    }
    ranges
}

/// The blocks among `indices` that are lines of writing. A picture, a table,
/// a code block and a rule are not text to format or indent.
fn written_blocks(note: &[note_blocks::Block], indices: &[usize]) -> Vec<usize> {
    indices.iter().copied().filter(|index| matches!(note[*index].kind, note_blocks::Kind::Text | note_blocks::Kind::Item)).collect()
}

/// A key that writes: it has a character, and no modifier that makes it a command.
unsafe fn writes(event: &NSEvent) -> bool {
    if event.modifierFlags().intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control) {
        return false;
    }
    let Some(characters) = event.characters() else { return false };
    // Arrows and function keys come as private-use characters. A dead key
    // has none yet: its accent is composed with the next key.
    characters.to_string().chars().next().is_none_or(|c| !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(&c))
}

impl MarkdownEditor {
    /// Blocks are selected and moved in a drawn note that can be written in.
    unsafe fn blocks_usable(&self) -> bool {
        let marked: bool = msg_send![self, hasMarkedText];
        self.isEditable() && !self.raw() && !marked
    }

    /// The block the selection began at and the one it was last taken to.
    /// A selection made with the pointer runs from its first block to its last.
    fn block_span(&self, note: &[note_blocks::Block], selected: &[usize]) -> (usize, usize) {
        let at = |byte: usize| note.binary_search_by_key(&byte, |block| block.bytes.start).ok()
            .filter(|index| selected.binary_search(index).is_ok());
        self.ivars().block_span.get()
            .and_then(|(anchor, head)| Some((at(anchor)?, at(head)?)))
            .unwrap_or((selected[0], selected[selected.len() - 1]))
    }

    /// Select the blocks from `anchor` to `head`, each with its deeper list
    /// items, and bring `head` into view.
    unsafe fn select_block_span(&self, source: &str, note: &[note_blocks::Block], anchor: usize, head: usize) {
        let ranges = note_blocks::span(note, anchor, head).map(|index| note[index].bytes.clone()).collect();
        self.select_blocks(source, ranges);
        self.ivars().block_span.set(Some((note[anchor].bytes.start, note[head].bytes.start)));
        self.reveal_block(head);
    }

    unsafe fn reveal_block(&self, index: usize) {
        let reveal = |rect: NSRect| {
            self.scrollRectToVisible(NSRect::new(
                NSPoint::new(rect.origin.x, rect.origin.y - 12.0),
                NSSize::new(1.0, rect.size.height + 24.0),
            ));
        };
        if let Some(outline) = self.with_measured_blocks(|_, boxes| boxes.get(index).copied().flatten()) {
            return reveal(outline.rect);
        }
        // A long selection can collapse to an unmeasured paragraph. The
        // first scroll replaces estimated paragraph heights with actual
        // heights, so let the document grow and correct the position once.
        let model = self.document_model();
        let ast = model.ast();
        let Some(block) = ast.blocks.get(index) else { return };
        let at = model.offsets.utf16_offset(block.bytes.start);
        let Some(manager) = self.textLayoutManager() else { return };
        let Some(content) = manager.textContentManager() else { return };
        ensure_utf16_range_layout(&manager, &content, NSRange::new(at, 1));
        for _ in 0..2 {
            let Some(rect) = layout_fragment_rect(self, at) else { break };
            if rect.origin.y + rect.size.height > self.frame().size.height {
                self.setFrameSize(self.frame().size);
            }
            reveal(rect);
        }
    }

    /// The blocks the text selection touches. The empty last line of a note
    /// is no block: a caret there touches none.
    unsafe fn caret_blocks(&self, source: &str, note: &[note_blocks::Block]) -> Vec<usize> {
        let mut touched = Vec::new();
        for value in self.selectedRanges().iter() {
            let range = value.rangeValue();
            let start = byte_for_utf16(source, range.location);
            let end = byte_for_utf16(source, range.location.saturating_add(range.length));
            if start >= source.len() && (source.is_empty() || source.ends_with('\n')) {
                continue;
            }
            let Some(first) = note_blocks::block_at(note, start) else { continue };
            // A selection that ends at the start of a line does not reach that line.
            let last = if end > start { note_blocks::block_at(note, end - 1).unwrap_or(first) } else { first };
            touched.extend(first..=last.max(first));
        }
        touched.sort_unstable();
        touched.dedup();
        touched
    }

    /// Escape while writing: the blocks the caret or the selection is in
    /// become the selection.
    unsafe fn select_caret_blocks(&self) -> bool {
        if !self.blocks_usable() {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ast = model.ast();
        let note = &*ast.blocks;
        let touched = self.caret_blocks(source, note);
        let (Some(first), Some(last)) = (touched.first().copied(), touched.last().copied()) else {
            return false;
        };
        self.select_block_span(source, note, first, last);
        true
    }

    /// ⌘A: every block of the note. They go, are copied and are written over
    /// together, pictures and tables with the text.
    unsafe fn select_all_blocks(&self) -> bool {
        if !self.blocks_usable() {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ast = model.ast();
        let note = &*ast.blocks;
        if note.is_empty() {
            return false;
        }
        self.select_blocks(source, note.iter().map(|block| block.bytes.clone()).collect());
        self.ivars().block_span.set(Some((note[0].bytes.start, note[note.len() - 1].bytes.start)));
        true
    }

    /// ↑ and ↓ over selected blocks. One block steps to its neighbour, a
    /// list item to its first deeper item; several let go of all but the one
    /// at that end. With Shift the selection grows or shrinks from where it began.
    unsafe fn step_block_selection(&self, down: bool, extend: bool) {
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ast = model.ast();
        let note = &*ast.blocks;
        let selected = self.selected_blocks(source, note);
        let (Some(first), Some(last)) = (selected.first().copied(), selected.last().copied()) else { return };
        let (anchor, head) = self.block_span(note, &selected);
        if !extend {
            let one = selected.iter().copied().eq(note_blocks::subtree(note, first));
            let to = match (one, down) {
                (true, true) => (first + 1).min(note.len() - 1),
                (true, false) => first.saturating_sub(1),
                // The last block, as the list item that holds it when that is selected too.
                (false, true) => selected.iter().copied().find(|index| note_blocks::subtree(note, *index).contains(&last)).unwrap_or(last),
                (false, false) => first,
            };
            return self.select_block_span(source, note, to, to);
        }
        // A step that selects the same blocks, into the deeper items of an
        // item already taken, is passed over.
        let current = note_blocks::span(note, anchor, head);
        if down && head >= anchor {
            if current.end < note.len() {
                self.select_block_span(source, note, anchor, current.end);
            }
            return;
        }
        let mut next = head;
        loop {
            next = match down {
                true if next + 1 < note.len() => next + 1,
                false if next > 0 => next - 1,
                _ => return,
            };
            if note_blocks::span(note, anchor, next) != current {
                return self.select_block_span(source, note, anchor, next);
            }
        }
    }

    /// ← and → let go of the blocks and leave the caret at that end of them,
    /// as they do with selected text.
    unsafe fn leave_block_selection(&self, end: bool) {
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ast = model.ast();
        let note = &*ast.blocks;
        let selected = self.selected_blocks(source, note);
        let ranges = block_text_ranges(source, note, &selected);
        self.clear_block_selection();
        let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else { return };
        let at = utf16_range(source, if end { last.end..last.end } else { first.start..first.start });
        self.setSelectedRange(at);
        self.scrollRangeToVisible(at);
    }

    /// Enter over selected blocks goes back to writing: the caret stands at
    /// the end of the first one, in the code of a code block, in the first
    /// cell of a table.
    unsafe fn edit_selected_block(&self) {
        use note_blocks::Kind;
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ast = model.ast();
        let note = &*ast.blocks;
        let selected = self.selected_blocks(source, note);
        let Some(block) = selected.first().map(|index| note[*index].clone()) else { return };
        self.clear_block_selection();
        let at = match block.kind {
            Kind::Table => {
                let table = self.subviews().into_iter().filter_map(|view| view.downcast::<InlineTable>().ok())
                    .find(|table| block.bytes.contains(&byte_for_utf16(source, table.ivars().range.get().location)));
                if let (Some(table), Some(window)) = (table, self.window()) {
                    if window.makeFirstResponder(Some(&table)) {
                        table.select((0, 0), (0, 0));
                        return;
                    }
                }
                block.bytes.end
            }
            Kind::Image => {
                let link = ast.images.iter().find(|link| block.bytes.contains(&link.bytes.start));
                if let Some(link) = link {
                    image_edit::select_image(self, Some(link.bytes.start));
                    return;
                }
                block.bytes.end
            }
            Kind::Code => ast.codes.iter()
                .find(|code| block.bytes.contains(&code.bytes.start))
                .map_or(block.bytes.end, |code| {
                    let body = source[code.open.end..code.close.start.max(code.open.end)].trim_end_matches(['\r', '\n']);
                    code.open.end + body.len()
                }),
            Kind::Rule => block.bytes.end,
            Kind::Blank | Kind::Text | Kind::Item => {
                let line = source[block.bytes.clone()].split(['\r', '\n']).next().unwrap_or("");
                block.bytes.start + line.len()
            }
        };
        let range = utf16_range(source, at..at);
        self.setSelectedRange(range);
        self.scrollRangeToVisible(range);
    }

    /// Tab and ⇧Tab over selected blocks move their list items a step in or
    /// out. The same blocks stay selected.
    unsafe fn indent_selected_blocks(&self, outdent: bool) {
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ast = model.ast();
        let note = &*ast.blocks;
        let selected = self.selected_blocks(source, note);
        if selected.is_empty() {
            return;
        }
        let span = self.block_span(note, &selected);
        // The last run first, so the offsets before it stay true.
        let mut result = source.clone();
        for run in block_text_ranges(source, note, &written_blocks(note, &selected)).into_iter().rev() {
            if let Some(edit) = markdown_input::indent_selected_lines(&result, run, outdent) {
                result.replace_range(edit.range, &edit.replacement);
            }
        }
        if result == *source || !commit_source(self, &result, None) {
            return;
        }
        let moved = note_structure(&result);
        if moved.len() != note.len() {
            return;
        }
        self.select_blocks(&result, selected.iter().map(|index| moved[*index].bytes.clone()).collect());
        self.ivars().block_span.set(Some((moved[span.0].bytes.start, moved[span.1].bytes.start)));
    }

    /// Take the selected blocks out and leave an empty line where the first
    /// of them stood, the caret on it: what is typed or pasted next takes
    /// their place.
    unsafe fn open_line_for_blocks(&self) -> bool {
        if self.ivars().selected_blocks.borrow().1.is_empty() || !self.blocks_usable() {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let (note, rows) = note_rows(source);
        let selected = self.selected_blocks(source, &note);
        if selected.is_empty() {
            return false;
        }
        // A replacement leaves one writing line in the original column.
        // Count only the further lines that actually leave it.
        let removed = if rows.iter().any(|row| row.side.contains(&selected[0])) {
            &selected[1..]
        } else {
            &selected
        };
        let counted = recounted(source, &note, &rows, removed, None, None);
        let (base, blocks) = counted.as_ref().map_or((source.as_str(), &note), |(counted, blocks)| (counted.as_str(), blocks));
        let Some((mut result, _)) = note_blocks::reordered(base, blocks, &selected, None) else {
            return false;
        };
        let mut caret = blocks[selected[0]].bytes.start.min(result.len());
        let newline = if source.contains("\r\n") { "\r\n" } else { "\n" };
        if caret < result.len() {
            result.insert_str(caret, newline);
        } else if !result.is_empty() && !result.ends_with('\n') {
            // The blocks ended the note: the line to write on comes after what is left.
            result.push_str(newline);
            caret = result.len();
        }
        self.clear_block_selection();
        // An empty line that was the selection is that line already.
        if result == *source {
            self.setSelectedRange(NSRange::new(model.offsets.utf16_offset(caret), 0));
            return true;
        }
        commit_source(self, &result, Some(caret))
    }

    /// Keys while blocks are selected. Returns whether the key was used up;
    /// any other key goes on to the note.
    unsafe fn block_selection_key(&self, event: &NSEvent) -> bool {
        use NSEventModifierFlags as Flags;
        if self.ivars().selected_blocks.borrow().1.is_empty() {
            return false;
        }
        let flags = event.modifierFlags();
        let command = flags.contains(Flags::Command);
        let shift = flags.contains(Flags::Shift);
        let plain = !flags.intersects(Flags::Command | Flags::Option | Flags::Control);
        let code = event.keyCode();
        match code {
            51 | 117 if plain => { self.delete_selected_blocks(); }
            53 if !command => { self.clear_block_selection(); }
            125 | 126 if plain => self.step_block_selection(code == 125, shift),
            123 | 124 if plain && !shift => self.leave_block_selection(code == 124),
            36 | 76 if plain && !shift => self.edit_selected_block(),
            48 if plain => self.indent_selected_blocks(shift),
            // ⌘⇧↑ and ⌘⇧↓ move the blocks (see `block_shortcut`).
            125 | 126 if flags & (Flags::Command | Flags::Shift | Flags::Option | Flags::Control) == Flags::Command | Flags::Shift => return false,
            // A command acts on the blocks or leaves them be, except one
            // that moves the caret away.
            _ if command && !matches!(code, 123..=126) => return false,
            // Scrolling by a page leaves the selection alone.
            115 | 116 | 119 | 121 => return false,
            _ => {
                // A key that writes replaces the blocks when its text
                // arrives (see `on_insert_text`); a syllable is composed in
                // their place. Any other key goes back to writing.
                if !writes(event) {
                    self.clear_block_selection();
                }
                return false;
            }
        }
        true
    }

    /// ⌘⇧↑ and ⌘⇧↓ move blocks one step: the selected ones, or those the
    /// caret or the text selection is in. Returns whether the key was the
    /// note's to take.
    unsafe fn block_shortcut(&self, event: &NSEvent) -> bool {
        use NSEventModifierFlags as Flags;
        let chord = event.modifierFlags() & (Flags::Command | Flags::Shift | Flags::Option | Flags::Control);
        let code = event.keyCode();
        if !matches!(code, 125 | 126) || chord != Flags::Command | Flags::Shift || !self.isEditable() || self.raw() {
            return false;
        }
        commit_composition(self);
        self.move_blocks_by_key(code == 125);
        true
    }

    unsafe fn move_blocks_by_key(&self, down: bool) {
        if !self.blocks_usable() {
            return;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let (note, rows) = note_rows(source);
        let selected = self.selected_blocks(source, &note);
        let writing = selected.is_empty();
        let chosen = if writing { self.caret_blocks(source, &note) } else { selected };
        let moving = note_blocks::with_subtrees(&note, &chosen);
        let (Some(first), Some(last)) = (moving.first().copied(), moving.last().copied()) else { return };
        // An unclosed fence would swallow whatever is moved below it.
        let open = unclosed_code(&model);
        if open.is_some_and(|index| moving.binary_search(&index).is_ok()) {
            return notice("닫히지 않은 코드 블록은 옮길 수 없습니다");
        }
        let Some((target, joining)) = note_blocks::step(&note, &rows, &moving, down) else { return };
        if open.is_some_and(|index| index < target) {
            return notice("코드 블록을 닫은 뒤 그 아래로 옮길 수 있습니다");
        }
        let Some((result, landed)) = moved_blocks(source, &note, &rows, &moving, Some(target), joining) else { return };
        // While writing, the caret and the selection go along with their text.
        let kept: Vec<NSRange> = self.selectedRanges().iter().map(|value| value.rangeValue()).collect();
        let from = note[first].bytes.start;
        let together = last + 1 - first == moving.len();
        self.clear_block_selection();
        if !commit_source(self, &result, Some(landed.end.min(result.len()))) {
            return;
        }
        if writing && together {
            let shifted = |unit: usize| {
                let byte = (landed.start + byte_for_utf16(source, unit).saturating_sub(from)).min(landed.end).min(result.len());
                utf16_offset(&result, (0..=byte).rev().find(|at| result.is_char_boundary(*at)).unwrap_or(0))
            };
            let values: Vec<_> = kept.iter().map(|range| {
                let (start, end) = (shifted(range.location), shifted(range.location + range.length));
                objc2_foundation::NSValue::valueWithRange(NSRange::new(start, end.saturating_sub(start)))
            }).collect();
            self.setSelectedRanges(&objc2_foundation::NSArray::from_retained_slice(&values));
            let shown: NSRange = msg_send![self, selectedRange];
            self.scrollRangeToVisible(shown);
            return;
        }
        let moved = note_structure(&result);
        let inside: Vec<usize> = (0..moved.len()).filter(|index| landed.start <= moved[*index].bytes.start && moved[*index].bytes.end <= landed.end).collect();
        let (Some(top), Some(bottom)) = (inside.first().copied(), inside.last().copied()) else { return };
        self.select_blocks(&result, inside.iter().map(|index| moved[*index].bytes.clone()).collect());
        self.ivars().block_span.set(Some((moved[top].bytes.start, moved[bottom].bytes.start)));
        self.reveal_block(if down { bottom } else { top });
    }

    /// A writing shortcut pressed over selected blocks acts on their text:
    /// ⌘B makes them bold, ⌘⌥1 makes them headings.
    unsafe fn format_selected_blocks(&self, event: &NSEvent) -> bool {
        // ⌘K over blocks stays the app's own command.
        if self.ivars().selected_blocks.borrow().1.is_empty() {
            return false;
        }
        use NSEventModifierFlags as Flags;
        let flags = event.modifierFlags();
        if !flags.contains(Flags::Command) || flags.contains(Flags::Control) || event.keyCode() == 40
            || (block_format_key(event.keyCode(), flags.contains(Flags::Option), flags.contains(Flags::Shift)).is_none() && inline_format(event).is_none())
            || !self.blocks_usable() {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ast = model.ast();
        let note = &*ast.blocks;
        let selected = self.selected_blocks(source, note);
        let ranges = block_text_ranges(source, note, &written_blocks(note, &selected));
        if ranges.iter().all(|range| range.is_empty()) {
            // Never apply a text command at an unrelated, dormant caret.
            notice("서식을 적용할 글이 없습니다");
            return true;
        }
        let values: Vec<_> = ranges.into_iter().filter(|range| !range.is_empty())
            .map(|range| objc2_foundation::NSValue::valueWithRange(utf16_range(source, range)))
            .collect();
        self.clear_block_selection();
        self.setSelectedRanges(&objc2_foundation::NSArray::from_retained_slice(&values));
        formatting_shortcut(self, event)
    }

    /// Paste where blocks are concerned. Over selected blocks the clipboard
    /// takes their place. Blocks copied from a note come back as blocks: on
    /// an empty line in its place, otherwise below the block the caret is
    /// in, and never in the middle of a line. Returns whether the paste was
    /// made here; `false` leaves it to the ordinary paste at the caret.
    unsafe fn paste_blocks(&self, plain: bool) -> bool {
        if !self.blocks_usable() {
            return false;
        }
        let board = NSPasteboard::generalPasteboard();
        if !self.ivars().selected_blocks.borrow().1.is_empty() {
            // Picture import opens the replacement line only after a
            // successful save. Empty or unsupported contents change nothing.
            if image_edit::has_clipboard_image() && image_edit::paste(self) {
                return true;
            }
            if board.stringForType(NSPasteboardTypeString).is_none_or(|s| s.length() == 0)
                || !self.open_line_for_blocks() {
                return true;
            }
        }
        // "그대로 붙여넣기" writes the clipboard at the caret as it is.
        if plain {
            return false;
        }
        let Some(copied) = board.stringForType(&NSString::from_str(NOTE_BLOCKS_TYPE)).map(|text| text.to_string()) else {
            return false;
        };
        // Another app may have left its own text with a stale mark.
        if copied.trim().is_empty() || board.stringForType(NSPasteboardTypeString).is_none_or(|text| !blocks_match_text(&copied, &text.to_string())) {
            return false;
        }
        let selection: NSRange = msg_send![self, selectedRange];
        if selection.length != 0 || self.selectedRanges().count() != 1 {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let caret = model.offsets.byte_for_utf16(selection.location);
        // Inside code and tables the clipboard is text like any other.
        if model.ast().codes.iter().any(|code| {
            code.open.end <= caret && caret <= code.close.start
                && (caret < code.bytes.end || caret == source.len())
        }) {
            return false;
        }
        let (note, rows) = note_rows(source);
        // A column beside a picture counts its lines: there the clipboard
        // is typed in like any other text, and the count follows.
        if note_blocks::block_at(&note, caret).is_some_and(|index| rows.iter().any(|row| row.side.contains(&index))) {
            return false;
        }
        let newline = if source.contains("\r\n") { "\r\n" } else { "\n" };
        // The line break that ends the last block is the line's own. A blank
        // line a table or a picture carries under it stays with it.
        let body = copied.strip_suffix('\n').map_or(copied.as_str(), |rest| rest.strip_suffix('\r').unwrap_or(rest));
        let normalized;
        let body = if newline == "\r\n" && body.contains('\n') {
            normalized = body.replace("\r\n", "\n").replace('\n', newline);
            normalized.as_str()
        } else if newline == "\n" && body.contains("\r\n") {
            normalized = body.replace("\r\n", newline);
            normalized.as_str()
        } else {
            body
        };
        let shown = body.trim_end_matches(['\r', '\n']).len();
        let line_start = source[..caret].rfind('\n').map_or(0, |at| at + 1);
        let line_end = source[caret..].find('\n').map_or(source.len(), |at| caret + at);
        let mut result = source.clone();
        let end = if source[line_start..line_end].trim().is_empty() {
            // Leave the whole existing line break in place, including CR.
            let end = line_end - usize::from(source[..line_end].ends_with('\r'));
            result.replace_range(line_start..end, body);
            line_start + shown
        } else {
            let own = note_blocks::block_at(&note, caret).map(|index| note_blocks::subtree(&note, index).end - 1);
            let after = own.map_or(source.len(), |index| note[index].bytes.end);
            let mut written = String::new();
            if !source[..after].ends_with('\n') {
                written.push_str(newline);
            }
            let end = after + written.len() + shown;
            written.push_str(body);
            if after < source.len() || source.ends_with('\n') {
                written.push_str(newline);
            }
            result.insert_str(after, &written);
            end
        };
        commit_source(self, &result, Some(end))
    }
}
