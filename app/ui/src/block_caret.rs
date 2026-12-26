// TextKit hit testing can only return a position in the existing string.
// Make blank writing rows addressable without placing the caret in a hidden
// table row, attachment link or closing fence.
// NOTE_ROW_PITCH, the height a blank line takes, is the editor's own.

impl MarkdownEditor {
    unsafe fn ends_with_rendered_attachment(&self) -> bool {
        let marked: bool = msg_send![self, hasMarkedText];
        if marked || !self.isEditable() {
            return false;
        }
        let model = self.document_model();
        let source = &*model.source;
        if source.ends_with('\n') {
            return false;
        }
        let ast = model.ast();
        if ast.tables.last().is_some_and(|table| table.bytes.end == source.len()) {
            return true;
        }
        if ast.images.last().is_some_and(|link| {
            source.get(link.bytes.end..).is_some_and(|tail| tail.trim().is_empty())
                && standalone(source, &link.bytes)
        }) {
            // The editor hides only resolved pictures. Its structure includes
            // offscreen pictures even before their views have been created.
            if !self.structure_now_in(&model).is_some_and(|structure| structure.ends_hidden(source)) {
                return false;
            }
            // A picture can disappear since the last edit. Reveal its link
            // before AppKit moves the caret, without writing into the note.
            let missing = self.ivars().image_layout.borrow().last().is_some_and(|image| {
                image.ordinal + 1 == ast.images.len() && !image.file.path.is_file()
            });
            if missing {
                invalidate_presentation(self);
                style_with_base(self, None);
            }
            return !missing;
        }
        self.subviews().iter().any(|view| {
            if let Some(table) = view.downcast_ref::<InlineTable>() {
                let range = table.ivars().range.get();
                return range.location + range.length == model.source_utf16_len;
            }
            false
        })
    }

    unsafe fn open_writing_line_after_attachment(&self) {
        let model = self.document_model();
        let separator = if model.source.contains("\r\n") { "\r\n\r\n" } else { "\n\n" };
        // The first blank line separates the attachment from its next block.
        // Match below-block clicks by opening a real, undoable writing row.
        let end = NSRange::new(model.source_utf16_len, 0);
        self.breakUndoCoalescing();
        self.insert_block_text(&NSString::from_str(separator), end);
        self.breakUndoCoalescing();
        let selection: NSRange = msg_send![self, selectedRange];
        self.scrollRangeToVisible(selection);
    }

    unsafe fn place_block_caret(&self, event: &NSEvent) -> bool {
        let marked: bool = msg_send![self, hasMarkedText];
        if !self.isEditable()
            || marked
            || event.clickCount() != 1
            || event.modifierFlags().intersects(
                NSEventModifierFlags::Shift
                    | NSEventModifierFlags::Command
                    | NSEventModifierFlags::Control
                    | NSEventModifierFlags::Option,
            )
        {
            return false;
        }
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let mut bottom = self
            .ivars()
            .code_panels
            .borrow()
            .iter()
            .map(|r| r.origin.y + r.size.height)
            .reduce(f64::max);
        for child in self.subviews() {
            let frame = child.frame();
            let byte = if let Some(table) = child.downcast_ref::<InlineTable>() {
                let model = self.document_model();
                let _guard = DocumentModelGuard::push(model.clone());
                byte_for_utf16(&model.source, table.ivars().range.get().location)
            } else if let Some(image) = child.downcast_ref::<InlineImage>() {
                image.ivars().link.borrow().bytes.start
            } else {
                continue;
            };
            // The page margins are not a column, and a sliver beside a wide
            // attachment is not room for one.
            let right = frame.origin.x + frame.size.width;
            let edge = self.bounds().size.width - EDITOR_INSET;
            let beside = (point.x >= right && point.x < edge && edge - right >= MIN_COLUMN_WIDTH / 2.)
                || (point.x < frame.origin.x && point.x >= EDITOR_INSET && frame.origin.x - EDITOR_INSET >= MIN_COLUMN_WIDTH / 2.);
            if beside && point.y >= frame.origin.y && point.y < frame.origin.y + frame.size.height {
                return self.place_beside(byte, frame, point);
            }
            bottom = Some(bottom.unwrap_or(0.).max(frame.origin.y + frame.size.height));
        }
        let Some(bottom) = bottom.filter(|b| point.y >= *b) else {
            return false;
        };
        let Some(window) = self.window() else {
            return false;
        };
        if !window.makeFirstResponder(Some(self)) {
            return false;
        }
        let end = NSRange::new(self.string().length(), 0);
        let screen: NSRect = msg_send![self, firstRectForCharacterRange:end actualRange:std::ptr::null_mut::<NSRange>()];
        if screen.size.height <= 0.0 {
            return false;
        }
        let last = self.convertRect_fromView(window.convertRectFromScreen(screen), None);
        if point.y < last.origin.y {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let ending = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        // An unfinished last line can end the column beside an attachment.
        // Ending it puts the caret line below the row, where the click was,
        // and the column keeps the lines it has.
        let (note, placed) = note_rows(source);
        if let Some(row) = placed.last().filter(|row| !source.ends_with('\n') && !row.side.is_empty() && row.side.end == note.len() && !is_attachment(&note[note.len() - 1])) {
            let floor = bottom.max(last.origin.y + last.size.height);
            let rows = 1 + ((point.y - floor) / NOTE_ROW_PITCH).floor().max(0.) as usize;
            let mut result = with_beside(source, &note[row.media], row.side.len()).unwrap_or_else(|| source.to_owned());
            result.push_str(&ending.repeat(rows));
            commit_source(self, &result, Some(result.len()));
            return true;
        }
        // Only a block that ends the note has no line below it to click.
        // Below ordinary text the caret goes to the end of that text, as in
        // a note without blocks, and no line is added.
        if !self.structure_now_in(&model).is_some_and(|structure| structure.ends_hidden(source)) {
            return false;
        }
        let mut rows = ((point.y - last.origin.y) / NOTE_ROW_PITCH).floor() as usize;
        // Imported blocks and the keyboard fence shortcut can end the document
        // without a terminating newline. Add the Markdown boundary before typing.
        if !source.ends_with('\n') {
            if table_previews(source)
                .last()
                .is_some_and(|t| t.bytes.end == source.len())
            {
                rows = 2 + ((point.y - bottom) / NOTE_ROW_PITCH).floor() as usize;
            } else if code_blocks(source)
                .last()
                .is_some_and(|b| !b.close.is_empty() && b.bytes.end == source.len())
                || images_cached(source)
                    .last()
                    .is_some_and(|i| i.bytes.end == source.len())
            {
                rows = 1
                    + ((point.y - last.origin.y - last.size.height).max(0.) / NOTE_ROW_PITCH)
                        .floor() as usize;
            } else if rows == 0 {
                // The final line contains ordinary text. Let AppKit choose its column.
                return false;
            }
        }
        if rows > 0 {
            self.breakUndoCoalescing();
            // A real empty paragraph gets its own horizontal position. The
            // extra EOF fragment inherits the preceding wrapped line’s inset.
            self.insert_block_text(&NSString::from_str(&ending.repeat(rows)), end);
            self.breakUndoCoalescing();
        }
        self.setSelectedRange(NSRange::new(end.location + rows * ending.len(), 0));
        true
    }

    /// A click in the empty column beside an attachment writes there. An
    /// attachment without a side block gets a blank one; following text stays below.
    unsafe fn place_beside(&self, byte: usize, frame: NSRect, point: NSPoint) -> bool {
        let Some(window) = self.window() else {
            return false;
        };
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let (note, rows) = note_rows(source);
        let Some(index) = note_blocks::block_at(&note, byte) else {
            return false;
        };
        let Some(row) = rows.iter().find(|r| r.media == index || r.side.contains(&index)) else {
            return false;
        };
        if !row.side.is_empty() {
            // Two attachments fill the row. Text beside one keeps native clicks
            // on its lines; below them the caret goes to the end of the column.
            let (first, side) = (row.side.start, row.side.end - 1);
            if rows.iter().any(|r| r.media == first) || row.side.contains(&index) || is_attachment(&note[first]) {
                return true;
            }
            let content = source[note[side].bytes.clone()].trim_end_matches(['\r', '\n']);
            let end = source[..note[side].bytes.start + content.len()].encode_utf16().count();
            let extra_line = note[side].bytes.end == source.len() && source.ends_with('\n');
            // An empty last line has no text to be below: the line above it has.
            let below = if content.is_empty() {
                side == first || paragraph_text_bottom(self, end - 1, false).is_none_or(|bottom| point.y >= bottom)
            } else {
                paragraph_text_bottom(self, end - 1, extra_line).is_none_or(|bottom| point.y >= bottom)
            };
            if !below || !window.makeFirstResponder(Some(self)) {
                return false;
            }
            self.setSelectedRange(NSRange::new(end, 0));
            return true;
        }
        let placement = if point.x < frame.origin.x { Placement::Right } else { Placement::Left };
        let Some(mut result) = with_placement(&source, &note[index], placement, frame.size.width) else {
            return false;
        };
        if !window.makeFirstResponder(Some(self)) {
            return false;
        }
        let ending = if source.contains("\r\n") { "\r\n" } else { "\n" };
        // The first blank line after an attachment is its Markdown separator,
        // so the side block is the line after that one.
        let mut end = result.len() - (source.len() - note[index].bytes.end);
        let block = &result[note[index].bytes.start..end];
        let missing = match block.strip_suffix('\n').map(|rest| rest.strip_suffix('\r').unwrap_or(rest)) {
            None => 2,
            Some(rest) if rest.ends_with('\n') => 0,
            Some(_) => 1,
        };
        result.insert_str(end, &ending.repeat(missing + 1));
        end += missing * ending.len();
        commit_source(self, &result, Some(end));
        true
    }
}

fn is_attachment(block: &note_blocks::Block) -> bool {
    matches!(block.kind, note_blocks::Kind::Image | note_blocks::Kind::Table)
}
