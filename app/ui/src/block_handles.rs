// Block handle, block selection and block moves. A block is one line of the
// note, or a whole code block, table or image; see note_blocks.rs.

const BLOCK_HANDLE_SIZE: NSSize = NSSize::new(12.0, 22.0);
/// Space between the handle and its block. The margin left of the handle stays free for block marquee drags.
const BLOCK_HANDLE_GAP: f64 = 1.0;

struct BlockHandleState {
    text: Weak<NSTextView>,
    /// Start byte of the block this handle belongs to.
    block: std::cell::Cell<usize>,
    drag: RefCell<Option<BlockDrag>>,
}

/// A handle drag in progress. The note cannot change until the button is released.
struct BlockDrag {
    origin: NSPoint,
    source: std::sync::Arc<String>,
    generation: u64,
    note: Vec<note_blocks::Block>,
    rows: Vec<note_blocks::Row>,
    open_code: Option<usize>,
    media_width: f64,
    moving: Vec<usize>,
    /// What a click without a drag leaves selected, and the blocks that
    /// selection runs from and to.
    clicked: Vec<usize>,
    span: Option<(usize, usize)>,
    dragged: bool,
    drop: Option<BlockDrop>,
}

/// A selection drag that started in the page margin.
struct BlockMarquee {
    down: Retained<NSEvent>,
    start: NSPoint,
    generation: u64,
    fingerprint: u64,
    /// First block reached going down, and last reached going up, even
    /// after the initial viewport has gone off screen.
    below: Option<usize>,
    above: Option<usize>,
    dragged: bool,
    /// Blocks already selected when a Shift drag began; the drag adds to them.
    base: Vec<usize>,
}
define_class!(
    #[unsafe(super = NSView)]
    #[name = "StologyBlockHandle"]
    #[thread_kind = MainThreadOnly]
    #[ivars = BlockHandleState]
    struct BlockHandle;
    impl BlockHandle {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool { true }
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::openHandCursor());
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            crate::theme::ink_muted_alpha(0.75).setFill();
            for row in 0..3 {
                for column in 0..2 {
                    let dot = NSRect::new(
                        NSPoint::new(2.0 + column as f64 * 5.0, 4.5 + row as f64 * 5.0),
                        NSSize::new(3.0, 3.0),
                    );
                    NSBezierPath::bezierPathWithOvalInRect(dot).fill();
                }
            }
        }
        // Under `guarded` like the editor's own entry points: a panic that
        // unwound into AppKit's event loop would end the app.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) { guarded((), || unsafe { self.begin_drag(event); }) }
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) { guarded((), || unsafe { self.continue_drag(event); }) }
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) { guarded((), || unsafe { self.finish_drag(); }) }
    }
);

/// Where a dragged block would land.
#[derive(Clone, Copy, PartialEq)]
enum BlockDrop {
    /// In front of this block (`blocks.len()` for the end of the note).
    Before(usize),
    /// Beside this attachment, which then takes the given placement.
    Beside(usize, Placement),
    /// Into the column of text beside this attachment, in front of this block
    /// (the block after the column for its end).
    Column(usize, usize),
}

/// A block's outline and the height of its first line.
#[derive(Clone, Copy)]
struct BlockBox {
    rect: NSRect,
    line: f64,
}

impl MarkdownEditor {
    /// Outline of every block in view coordinates. Attachments use their
    /// overlay; text uses its lines without the spacing around them.
    unsafe fn block_boxes(&self, source: &str, note: &[note_blocks::Block]) -> Vec<Option<BlockBox>> {
        // Lay out only the visible viewport (+ margin) rather than the entire document.
        let laid_out_range = if let Some(manager) = self.textLayoutManager() {
            if let Some(content) = manager.textContentManager() {
                ensure_viewport_layout(self, &manager, &content, &[], &[])
            } else {
                None
            }
        } else {
            None
        };
        let mut overlays = Vec::new();
        for child in self.subviews() {
            if let Some(image) = child.downcast_ref::<InlineImage>() {
                overlays.push((image.ivars().link.borrow().bytes.start, image.content_frame()));
            } else if let Some(table) = child.downcast_ref::<InlineTable>() {
                overlays.push((byte_for_utf16(source, table.ivars().range.get().location), child.frame()));
            }
        }
        let sides = self.ivars().sides.borrow();
        let full = (self.bounds().size.width - 2.0 * EDITOR_INSET).max(80.0);
        let origin = self.textContainerOrigin();
        note.iter().enumerate().map(|(index, block)| {
            if is_attachment(block) {
                if let Some((_, rect)) = overlays.iter().find(|(byte, _)| block.bytes.contains(byte)) {
                    return Some(BlockBox { rect: *rect, line: rect.size.height.min(NOTE_LINE_HEIGHT) });
                }
            }
            let units = utf16_offset(source, block.bytes.start);
            let content = source[block.bytes.clone()].trim_end_matches(['\r', '\n']);
            let end_units = utf16_offset(source, block.bytes.start + content.len());
            if laid_out_range.is_some_and(|(lo, hi)| end_units < lo || units > hi) {
                return None;
            }
            let length = end_units - units;
            let first = laid_out_fragment(self, units).or_else(|| {
                let manager = self.textLayoutManager()?;
                let content_mgr = manager.textContentManager()?;
                ensure_utf16_range_layout(&manager, &content_mgr, NSRange::new(units, 1));
                laid_out_fragment(self, units)
            })?;
            let line = fragment_lines(&first)?.firstObject()?.typographicBounds();
            let top = origin.y + first.layoutFragmentFrame().origin.y + line.origin.y;
            let extra_line = index + 1 == note.len() && source.ends_with('\n');
            let end_loc = units + length.saturating_sub(1);
            let bottom = paragraph_text_bottom(self, end_loc, extra_line).or_else(|| {
                let manager = self.textLayoutManager()?;
                let content_mgr = manager.textContentManager()?;
                ensure_utf16_range_layout(&manager, &content_mgr, NSRange::new(end_loc, 1));
                paragraph_text_bottom(self, end_loc, extra_line)
            })?;
            let (x, width) = match sides.iter().find(|s| s.bytes.contains(&block.bytes.start)) {
                Some(s) => (EDITOR_INSET + s.left, s.right.map_or(full - s.left, |right| right + LINE_PADDING)),
                None => (EDITOR_INSET, full),
            };
            Some(BlockBox {
                rect: NSRect::new(NSPoint::new(x, top), NSSize::new(width, (bottom - top).max(1.0))),
                line: line.size.height,
            })
        }).collect()
    }

    /// The block under the pointer. The margin left of a block belongs to it,
    /// so its handle can be reached.
    fn block_at_point(boxes: &[Option<BlockBox>], point: NSPoint) -> Option<usize> {
        let reach = BLOCK_HANDLE_SIZE.width + 8.0;
        let inside = |index: &usize| boxes[*index].is_some_and(|b| {
            point.y >= b.rect.origin.y - 5.0 && point.y < b.rect.origin.y + b.rect.size.height + 5.0
                && point.x >= b.rect.origin.x - reach && point.x < b.rect.origin.x + b.rect.size.width
        });
        // Prefer the narrowest match: an attachment or side block over the row.
        (0..boxes.len()).filter(inside).min_by(|a, b| {
            boxes[*a].unwrap().rect.size.width.total_cmp(&boxes[*b].unwrap().rect.size.width)
        })
    }

    /// Blocks and their outlines, measured once per generation/layout without copying on cache hit.
    unsafe fn with_measured_blocks<R>(
        &self,
        f: impl FnOnce(&[note_blocks::Block], &[Option<BlockBox>]) -> R,
    ) -> R {
        let gen = self.ivars().edit_generation.get();
        let utf16_len = self.string().length();
        let width = self.bounds().size.width;
        let laid_out_bounds = self.ivars().laid_out_bounds.get();
        if let Some(cached) = self.ivars().block_cache.borrow().as_ref().filter(|cached| {
            cached.edit_generation == gen
                && cached.utf16_len == utf16_len
                && cached.width == width
                && cached.laid_out_bounds == laid_out_bounds
        }) {
            return f(&cached.note, &cached.boxes);
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let note = model.ast().blocks.clone();
        let boxes = self.block_boxes(&model.source, &note);
        let cache = BlockCache {
            edit_generation: model.edit_generation,
            utf16_len: model.source_utf16_len,
            fingerprint: model.fingerprint,
            width,
            laid_out_bounds: self.ivars().laid_out_bounds.get(),
            note,
            boxes,
        };
        *self.ivars().block_cache.borrow_mut() = Some(cache);
        let borrow = self.ivars().block_cache.borrow();
        let cached = borrow.as_ref().unwrap();
        f(&cached.note, &cached.boxes)
    }

    /// Blocks and their outlines, measured once per layout.
    unsafe fn measured_blocks(&self) -> (Vec<note_blocks::Block>, Vec<Option<BlockBox>>) {
        self.with_measured_blocks(|note, boxes| (note.to_vec(), boxes.to_vec()))
    }

    unsafe fn block_handle(&self) -> Retained<BlockHandle> {
        if let Some(handle) = self.subviews().into_iter().find_map(|v| v.downcast::<BlockHandle>().ok()) {
            return handle;
        }
        let allocated = BlockHandle::alloc(self.mtm()).set_ivars(BlockHandleState {
            text: Weak::new(self),
            block: Default::default(),
            drag: Default::default(),
        });
        let handle: Retained<BlockHandle> = msg_send![super(allocated), initWithFrame:NSRect::new(NSPoint::ZERO, BLOCK_HANDLE_SIZE)];
        handle.setHidden(true);
        handle.setAccessibilityLabel(Some(&NSString::from_str("블록 손잡이 · 끌어서 이동, 클릭해서 선택")));
        handle.setToolTip(Some(&NSString::from_str("끌어서 이동 · 클릭해서 선택")));
        self.addSubview(&handle);
        handle
    }

    /// Show the handle beside the block under the pointer.
    unsafe fn hover_block(&self, point: Option<NSPoint>) {
        let marked: bool = msg_send![self, hasMarkedText];
        let Some(point) = point.filter(|_| self.isEditable() && !marked && !image_edit::interacting() && !table_cell_is_editing(self)) else {
            if let Some(handle) = self.subviews().into_iter().find_map(|v| v.downcast::<BlockHandle>().ok()) {
                handle.setHidden(true);
            }
            return;
        };
        let handle = self.block_handle();
        let frame = handle.frame();
        if !handle.isHidden() && point.x >= frame.origin.x - 4.0 && point.x < frame.origin.x + frame.size.width + 4.0
            && point.y >= frame.origin.y && point.y < frame.origin.y + frame.size.height {
            return;
        }
        self.with_measured_blocks(|note, boxes| {
            match Self::block_at_point(boxes, point) {
                Some(index) => self.place_block_handle(&handle, note[index].bytes.start, boxes[index].unwrap()),
                None => handle.setHidden(true),
            }
        });
    }

    unsafe fn place_block_handle(&self, handle: &BlockHandle, block: usize, outline: BlockBox) {
        handle.ivars().block.set(block);
        let origin = NSPoint::new(
            (outline.rect.origin.x - BLOCK_HANDLE_SIZE.width - BLOCK_HANDLE_GAP).max(2.0),
            outline.rect.origin.y + (outline.line - BLOCK_HANDLE_SIZE.height) / 2.0,
        );
        if handle.frame().origin != origin {
            handle.setFrameOrigin(origin);
        }
        if handle.isHidden() {
            handle.setHidden(false);
        }
    }

    /// Indices of the selected blocks, when the note has not changed since.
    fn selected_blocks(&self, source: &str, note: &[note_blocks::Block]) -> Vec<usize> {
        let (print, ranges) = &*self.ivars().selected_blocks.borrow();
        if ranges.is_empty() || *print != fingerprint_for(source) {
            return Vec::new();
        }
        // Ranges are in source order. Skip straight to the first match and
        // advance through adjacent ranges without rescanning the selection.
        let mut index = 0;
        ranges.iter().filter_map(|range| {
            if note.get(index).is_some_and(|block| block.bytes.start < range.start) {
                index += note[index..].partition_point(|block| block.bytes.start < range.start);
            }
            let found = index;
            if note.get(found).is_none_or(|block| block.bytes != *range) {
                return None;
            }
            index += 1;
            Some(found)
        }).collect()
    }

    /// Handing the selection to blocks must dismiss the text toolbar and
    /// image handles too. Escape or a later key should not act on both.
    unsafe fn leave_text_for_blocks(&self) {
        image_edit::select_image(self, None);
        if self.slash_open() {
            self.slash_close();
        }
        let selection: NSRange = msg_send![self, selectedRange];
        if selection.length > 0 || self.selectedRanges().count() > 1 {
            self.setSelectedRange(NSRange::new(selection.location + selection.length, 0));
        }
        if !self.ivars().links.borrow().2.is_empty() {
            if let Some(link_box) = self.link_box().filter(|view| !view.isHidden()) {
                link_box.put_away();
            }
        }
    }

    unsafe fn select_blocks(&self, source: &str, mut ranges: Vec<Range<usize>>) {
        if !ranges.is_empty() && self.ivars().selected_blocks.borrow().1.is_empty() {
            self.leave_text_for_blocks();
        }
        if !ranges.is_sorted_by_key(|range| range.start) {
            ranges.sort_unstable_by_key(|range| range.start);
        }
        *self.ivars().selected_blocks.borrow_mut() = (fingerprint_for(source), ranges);
        self.ivars().block_span.set(None);
        self.refresh_blocks();
        // The caret does not blink beside selected blocks (see `shouldDrawInsertionPoint`).
        self.updateInsertionPointStateAndRestartTimer(true);
    }

    /// After any layout: drop a stale selection, redraw the marks and keep
    /// the handle on its block.
    unsafe fn refresh_blocks(&self) {
        let handle = self.subviews().into_iter().find_map(|v| v.downcast::<BlockHandle>().ok());
        let empty = self.ivars().selected_blocks.borrow().1.is_empty();
        if empty && handle.as_ref().is_none_or(|h| h.isHidden()) {
            return;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let stale = self.ivars().selected_blocks.borrow().0 != model.fingerprint;
        if stale {
            self.ivars().selected_blocks.borrow_mut().1.clear();
        }
        self.with_measured_blocks(|note, boxes| {
            let marks = self.selected_blocks(&model.source, note).into_iter().filter_map(|i| boxes[i].map(|b| b.rect)).collect();
            *self.ivars().block_marks.borrow_mut() = marks;
            if let Some(handle) = handle.filter(|h| !h.isHidden()) {
                let block = handle.ivars().block.get();
                match note.binary_search_by_key(&block, |b| b.bytes.start).ok().and_then(|i| boxes[i]) {
                    Some(outline) => self.place_block_handle(&handle, block, outline),
                    None => handle.setHidden(true),
                }
            }
        });
        self.setNeedsDisplay(true);
    }

    unsafe fn clear_block_selection(&self) -> bool {
        self.ivars().block_span.set(None);
        if self.ivars().selected_blocks.borrow().1.is_empty() {
            return false;
        }
        self.ivars().selected_blocks.borrow_mut().1.clear();
        self.ivars().block_marks.borrow_mut().clear();
        self.setNeedsDisplay(true);
        self.updateInsertionPointStateAndRestartTimer(true);
        true
    }

    /// The selected blocks as Markdown, for the pasteboard.
    unsafe fn copy_selected_blocks(&self) -> bool {
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let note = &*model.ast().blocks;
        let selected = self.selected_blocks(source, note);
        if selected.is_empty() {
            return false;
        }
        let mut text = String::new();
        for index in &selected {
            // A last line without its line break still ends where the next block begins.
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&source[note[*index].bytes.clone()]);
        }
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        let text = NSString::from_str(&text);
        pasteboard.setString_forType(&text, NSPasteboardTypeString);
        // The mark that brings them back as blocks when pasted into a note.
        pasteboard.setString_forType(&text, &NSString::from_str(NOTE_BLOCKS_TYPE));
        true
    }

    unsafe fn delete_selected_blocks(&self) -> bool {
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let (note, rows) = note_rows(source);
        let selected = self.selected_blocks(&source, &note);
        // A column loses the lines deleted from it, not the text below it.
        let counted = recounted(&source, &note, &rows, &selected, None, None);
        let (base, blocks) = counted.as_ref().map_or((source.as_str(), &note), |(counted, blocks)| (counted.as_str(), blocks));
        let Some((result, _)) = note_blocks::reordered(base, blocks, &selected, None) else {
            return false;
        };
        let caret = blocks[selected[0]].bytes.start.min(result.len());
        self.clear_block_selection();
        commit_source(self, &result, Some(caret))
    }

    fn draw_block_marks(&self) {
        let tint = crate::theme::accent_glow(0.13);
        tint.setFill();
        for mark in self.ivars().block_marks.borrow().iter() {
            let outline = NSRect::new(
                NSPoint::new(mark.origin.x - 3.0, mark.origin.y - 3.0),
                NSSize::new(mark.size.width + 6.0, mark.size.height + 6.0),
            );
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(outline, 5.0, 5.0).fill();
        }
        if let Some(area) = self.ivars().block_marquee.get() {
            tint.setFill();
            NSBezierPath::bezierPathWithRect(area).fill();
            crate::theme::accent_glow(0.55).setStroke();
            NSBezierPath::bezierPathWithRect(area).stroke();
        }
        if let Some(line) = self.ivars().block_drop.get() {
            crate::theme::accent().setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(line, 1.0, 1.0).fill();
        }
    }

    /// A drag that starts in the page margin selects every block it passes.
    /// Until the pointer moves it may still be a plain click.
    unsafe fn begin_block_marquee(&self, event: &NSEvent) -> bool {
        let marked: bool = msg_send![self, hasMarkedText];
        let start = self.convertPoint_fromView(event.locationInWindow(), None);
        let margin = start.x < EDITOR_INSET - 2.0 || start.x > self.bounds().size.width - EDITOR_INSET + 2.0;
        let flags = event.modifierFlags();
        if !margin || !self.isEditable() || marked || event.clickCount() != 1
            || flags.intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option)
        {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let (below, above, base) = self.with_measured_blocks(|note, boxes| {
            let below = boxes.iter().position(|b| b.is_some_and(|b| start.y < b.rect.origin.y + b.rect.size.height));
            let above = boxes.iter().rposition(|b| b.is_some_and(|b| b.rect.origin.y < start.y));
            let base = if flags.contains(NSEventModifierFlags::Shift) {
                self.selected_blocks(&model.source, note)
            } else {
                Vec::new()
            };
            (below, above, base)
        });
        *self.ivars().marquee.borrow_mut() = Some(BlockMarquee {
            down: Retained::retain(event as *const NSEvent as *mut NSEvent).expect("live event"),
            start, generation: model.edit_generation, fingerprint: model.fingerprint,
            below, above, dragged: false, base,
        });
        true
    }

    unsafe fn continue_block_marquee(&self, event: &NSEvent) -> bool {
        let mut active = self.ivars().marquee.borrow_mut();
        let Some(marquee) = active.as_mut() else {
            return false;
        };
        let location = event.locationInWindow();
        let origin = marquee.down.locationInWindow();
        if !marquee.dragged {
            if (location.x - origin.x).hypot(location.y - origin.y) < 4.0 {
                return true;
            }
            marquee.dragged = true;
            self.leave_text_for_blocks();
        }
        self.autoscroll(event);
        if marquee.generation != self.ivars().edit_generation.get() {
            return true;
        }
        let point = self.convertPoint_fromView(location, None);
        let (top, bottom) = (marquee.start.y.min(point.y), marquee.start.y.max(point.y));
        self.ivars().block_marquee.set(Some(NSRect::new(
            NSPoint::new(marquee.start.x.min(point.x), top),
            NSSize::new((marquee.start.x - point.x).abs(), bottom - top),
        )));
        self.with_measured_blocks(|note, boxes| {
            // Keep blocks between the two screens selected without forcing
            // TextKit to lay them out. Only visible ones need highlights.
            let hit = |b: BlockBox| b.rect.origin.y < bottom && top < b.rect.origin.y + b.rect.size.height;
            let ends = if point.y >= marquee.start.y {
                marquee.below.zip(boxes.iter().rposition(|b| b.is_some_and(hit)))
            } else {
                boxes.iter().position(|b| b.is_some_and(hit)).zip(marquee.above)
            };
            let mut base = marquee.base.iter().copied().peekable();
            let mut selected = self.ivars().selected_blocks.borrow_mut();
            let mut marks = self.ivars().block_marks.borrow_mut();
            selected.0 = marquee.fingerprint;
            selected.1.clear();
            marks.clear();
            for (index, outline) in boxes.iter().enumerate() {
                let kept = base.next_if_eq(&index).is_some();
                if kept || (ends.is_some_and(|(a, b)| a <= index && index <= b) && outline.is_none_or(hit)) {
                    selected.1.push(note[index].bytes.clone());
                    if let Some(outline) = outline {
                        marks.push(outline.rect);
                    }
                }
            }
            let span = selected.1.first().zip(selected.1.last()).map(|(a, b)| {
                if point.y >= marquee.start.y { (a.start, b.start) } else { (b.start, a.start) }
            });
            self.ivars().block_span.set(span);
        });
        drop(active);
        self.setNeedsDisplay(true);
        true
    }

    /// Returns the press event when the pointer never moved: an ordinary click.
    unsafe fn finish_block_marquee(&self) -> Option<Option<Retained<NSEvent>>> {
        let marquee = self.ivars().marquee.borrow_mut().take()?;
        self.ivars().block_marquee.set(None);
        self.setNeedsDisplay(true);
        if !marquee.dragged {
            // A Shift click that never moved is an ordinary click: the kept
            // selection goes, as it does for any other click.
            self.clear_block_selection();
            return Some(Some(marquee.down));
        }
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(self));
        }
        self.updateInsertionPointStateAndRestartTimer(true);
        Some(None)
    }
}

/// Choose the drop for a pointer position. Attachments take a block beside
/// them at their left and right edges, a column of text takes lines of text
/// between its own; everywhere else blocks go between rows.
fn block_drop(
    note: &[note_blocks::Block],
    rows: &[note_blocks::Row],
    boxes: &[Option<BlockBox>],
    moving: &[usize],
    point: NSPoint,
) -> Option<BlockDrop> {
    let first = *moving.first()?;
    let last = *moving.last()?;
    let contiguous = last + 1 - first == moving.len();
    for row in rows {
        // Two attachments already fill their row.
        let filled = !row.side.is_empty() && is_attachment(&note[row.side.start]);
        let Some(outline) = boxes[row.media].filter(|_| !moving.contains(&row.media) && !filled) else {
            continue;
        };
        let rect = outline.rect;
        // The top and bottom quarters stay ordinary boundaries above and below.
        let band = rect.size.height / 4.0;
        if point.y < rect.origin.y + band || point.y >= rect.origin.y + rect.size.height - band {
            continue;
        }
        let edge = 32.0_f64.min(rect.size.width / 4.0);
        let free = row.side.clone().all(|side| moving.contains(&side));
        let right = rect.origin.x + rect.size.width;
        if point.x >= right - edge && (free || point.x < right) {
            return Some(BlockDrop::Beside(row.media, Placement::Left));
        }
        // The page margin is where handles are dragged, so it is not a side.
        if point.x < rect.origin.x + edge && (point.x >= rect.origin.x || (free && rect.origin.x > EDITOR_INSET + MIN_COLUMN_WIDTH / 2.0)) {
            return Some(BlockDrop::Beside(row.media, Placement::Right));
        }
    }
    // Lines of text dropped on a column of text go between its lines.
    let column = |row: &&note_blocks::Row| !row.side.is_empty() && note_blocks::stacks(note[row.side.start].kind) && !moving.contains(&row.media);
    if moving.iter().all(|index| note_blocks::stacks(note[*index].kind)) {
        for row in rows.iter().filter(column) {
            let (Some(media), Some(top), Some(bottom)) = (boxes[row.media], boxes[row.side.start], boxes[row.side.end - 1]) else {
                continue;
            };
            let floor = (media.rect.origin.y + media.rect.size.height).max(bottom.rect.origin.y + bottom.rect.size.height);
            let across = point.x >= top.rect.origin.x && point.x < top.rect.origin.x + top.rect.size.width;
            if !across || point.y < media.rect.origin.y.min(top.rect.origin.y) || point.y >= floor {
                continue;
            }
            let at = row.side.clone()
                .find(|index| boxes[*index].is_some_and(|b| point.y < b.rect.origin.y + b.rect.size.height / 2.0))
                .unwrap_or(row.side.end);
            let inside = moving.iter().all(|index| row.side.contains(index));
            return (!(inside && contiguous && (first..=last + 1).contains(&at))).then_some(BlockDrop::Column(row.media, at));
        }
    }
    // A side block shares its row, so only the row's first block is a boundary.
    let target = boxes.iter().enumerate().find_map(|(index, outline)| {
        let rect = outline.as_ref()?.rect;
        (point.y < rect.origin.y + rect.size.height / 2.0 && !rows.iter().any(|row| row.side.contains(&index)))
            .then_some(index)
    }).or_else(|| {
        // If the pointer outruns autoscroll, don't infer the end of the
        // document from the bottom of a partially laid-out viewport.
        boxes.last().is_some_and(Option::is_some).then_some(note.len())
    })?;
    // A line dropped below its row leaves the column even where it stays in place.
    let leaves = rows.iter().filter(column).any(|row| row.side.len() > 1 && moving.iter().any(|index| row.side.contains(index)));
    (!(contiguous && !leaves && (first..=last + 1).contains(&target)) && !moving.contains(&target)).then_some(BlockDrop::Before(target))
}

/// The note after the drop and the byte range the moved blocks land in.
fn dropped(source: &str, note: &[note_blocks::Block], rows: &[note_blocks::Row], moving: &[usize], drop: BlockDrop, width: f64) -> Option<(String, Range<usize>)> {
    match drop {
        BlockDrop::Before(target) => moved_blocks(source, note, rows, moving, Some(target), None),
        BlockDrop::Column(media, at) => moved_blocks(source, note, rows, moving, Some(at), Some(media)),
        BlockDrop::Beside(media, placement) => {
            // Only the attachment's markup changes length, so indices hold.
            let placed = with_placement(source, &note[media], placement, width)?;
            let (blocks, mut placed_rows) = note_rows(&placed);
            if blocks.len() != note.len() {
                return None;
            }
            // A whole-row attachment had no column: the dropped blocks open it.
            if rows.iter().any(|row| row.media == media && row.placement == Placement::Full) {
                if let Some(row) = placed_rows.iter_mut().find(|row| row.media == media) {
                    row.side = media + 1..media + 1;
                }
            }
            match moved_blocks(&placed, &blocks, &placed_rows, moving, Some(media + 1), Some(media)) {
                Some(result) => Some(result),
                // Already right after the attachment: only the placement changes.
                None => (placed != source).then(|| {
                    let range = blocks[moving[0]].bytes.start..blocks[*moving.last().unwrap()].bytes.end;
                    (placed, range)
                }),
            }
        }
    }
}

/// Selected blocks that hold text, without measuring the layout.
pub unsafe fn selected_block_count(text: &NSTextView) -> usize {
    let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return 0 };
    if editor.ivars().selected_blocks.borrow().1.is_empty() { return 0; }
    let model = editor.document_model();
    let (print, ranges) = &*editor.ivars().selected_blocks.borrow();
    if *print != model.fingerprint { return 0; }
    ranges.iter().filter(|r| model.source.get((*r).clone()).is_some_and(|t| !t.trim().is_empty())).count()
}

/// What attaching the selected blocks now would send.
pub unsafe fn note_excerpt(text: &NSTextView, title: &str) -> Result<note_context::Excerpt, String> {
    let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return Err("노트를 열어 주세요".into()) };
    let model = editor.document_model();
    let _guard = DocumentModelGuard::push(model.clone());
    let note = &*model.ast().blocks;
    let selected = editor.selected_blocks(&model.source, note);
    note_context::excerpt(title, &model.source, note, &selected)
}

/// Select the blocks a question was about and scroll them near the top.
pub unsafe fn reveal_blocks(text: &NSTextView, blocks: &[Range<usize>], heads: &[String]) -> bool {
    let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return false };
    let model = editor.document_model();
    let _guard = DocumentModelGuard::push(model.clone());
    let source = &*model.source;
    let note = &*model.ast().blocks;
    let found = note_context::locate(source, note, blocks, heads);
    let Some(first) = found.first().copied() else { return false };
    editor.scrollRangeToVisible(utf16_range(source, note[first].bytes.start..note[first].bytes.start));
    *editor.ivars().block_cache.borrow_mut() = None;
    editor.select_blocks(source, found.iter().map(|i| note[*i].bytes.clone()).collect());
    editor.with_measured_blocks(|_, boxes| {
        if let Some(outline) = boxes.get(first).copied().flatten() {
            editor.scrollPoint(NSPoint::new(0.0, (outline.rect.origin.y - 48.0).max(0.0)));
        }
    });
    true
}

impl BlockHandle {
    unsafe fn begin_drag(&self, event: &NSEvent) {
        let Some(text) = self.ivars().text.load() else {
            return;
        };
        let (Some(editor), Some(window)) = (text.downcast_ref::<MarkdownEditor>(), self.window()) else {
            return;
        };
        let marked: bool = msg_send![&*text, hasMarkedText];
        if !text.isEditable() || marked || !window.makeFirstResponder(Some(&text)) {
            return;
        }
        let model = editor.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = model.source.clone();
        let (note, rows) = note_rows(&source);
        let Ok(own) = note.binary_search_by_key(&self.ivars().block.get(), |b| b.bytes.start) else {
            return;
        };
        let selected = editor.selected_blocks(&source, &note);
        // Shift takes every block from where the selection began to this
        // one, ⌘ adds this block or lets go of it, as in any list. A click
        // then selects them and a drag moves them.
        let flags = event.modifierFlags();
        let own_blocks: Vec<usize> = note_blocks::subtree(&note, own).collect();
        let held = (!selected.is_empty()).then(|| editor.block_span(&note, &selected));
        let (moving, clicked, span) = match held {
            Some((anchor, _)) if flags.contains(NSEventModifierFlags::Shift) => {
                let range: Vec<usize> = note_blocks::span(&note, anchor, own).collect();
                (range.clone(), range, Some((anchor, own)))
            }
            Some(_) if flags.contains(NSEventModifierFlags::Command) && selected.contains(&own) => {
                let rest = selected.iter().copied().filter(|index| !own_blocks.contains(index)).collect();
                (selected, rest, None)
            }
            Some((anchor, _)) if flags.contains(NSEventModifierFlags::Command) => {
                let mut joined: Vec<usize> = selected.into_iter().chain(own_blocks).collect();
                joined.sort_unstable();
                joined.dedup();
                (joined.clone(), joined, Some((anchor, own)))
            }
            Some(span) if selected.contains(&own) => (selected.clone(), selected, Some(span)),
            _ => (own_blocks.clone(), own_blocks, Some((own, own))),
        };
        let open_code = unclosed_code(&model);
        *self.ivars().drag.borrow_mut() = Some(BlockDrag {
            origin: event.locationInWindow(), source, generation: model.edit_generation,
            note, rows, open_code, media_width: 280.0, moving, clicked, span, dragged: false, drop: None,
        });
    }

    unsafe fn continue_drag(&self, event: &NSEvent) {
        let Some(text) = self.ivars().text.load() else {
            return;
        };
        let Some(editor) = text.downcast_ref::<MarkdownEditor>() else {
            return;
        };
        let mut active = self.ivars().drag.borrow_mut();
        let Some(drag) = active.as_mut() else {
            return;
        };
        if drag.generation != editor.ivars().edit_generation.get() {
            drag.drop = None;
            editor.ivars().block_drop.set(None);
            return;
        }
        let location = event.locationInWindow();
        let lifted = !drag.dragged && (location.x - drag.origin.x).hypot(location.y - drag.origin.y) >= 4.0;
        if lifted {
            // What is being carried shows as selected for the whole drag.
            drag.dragged = true;
            editor.select_blocks(&drag.source, drag.moving.iter().map(|index| drag.note[*index].bytes.clone()).collect());
        }
        // An unclosed fence would swallow whatever is moved below it.
        if !drag.dragged {
            return;
        }
        if drag.open_code.is_some_and(|code| drag.moving.binary_search(&code).is_ok()) {
            if lifted {
                notice("닫히지 않은 코드 블록은 옮길 수 없습니다");
            }
            return;
        }
        NSCursor::closedHandCursor().set();
        text.autoscroll(event);
        let point = text.convertPoint_fromView(location, None);
        // Scrolling during a drag can replace the visible set of blocks.
        // Reuse the same measured viewport as hover and selection.
        let line = editor.with_measured_blocks(|_, boxes| {
            drag.drop = block_drop(&drag.note, &drag.rows, boxes, &drag.moving, point)
                .filter(|drop| !matches!(*drop, BlockDrop::Before(at) if drag.open_code.is_some_and(|code| at > code)));
            let drop = drag.drop?;
            if let BlockDrop::Beside(media, _) = drop {
                drag.media_width = boxes[media]?.rect.size.width;
            }
            block_drop_line(drop, &drag.rows, boxes, text.bounds().size.width)
        });
        if editor.ivars().block_drop.replace(line) != line {
            text.setNeedsDisplay(true);
        }
    }

    /// A click selects the block; a drag moves it, as one undo step.
    unsafe fn finish_drag(&self) {
        let _keep = Retained::retain(self as *const BlockHandle as *mut BlockHandle);
        let Some(drag) = self.ivars().drag.borrow_mut().take() else {
            return;
        };
        let Some(text) = self.ivars().text.load() else {
            return;
        };
        let Some(editor) = text.downcast_ref::<MarkdownEditor>() else {
            return;
        };
        editor.ivars().block_drop.set(None);
        text.setNeedsDisplay(true);
        let model = editor.document_model();
        if model.edit_generation != drag.generation || model.source != drag.source || !editor.blocks_usable() {
            return;
        }
        let _guard = DocumentModelGuard::push(model);
        if !drag.dragged {
            let ranges = drag.clicked.iter().map(|i| drag.note[*i].bytes.clone()).collect();
            editor.select_blocks(&drag.source, ranges);
            editor.ivars().block_span.set(drag.span.map(|(anchor, head)| (drag.note[anchor].bytes.start, drag.note[head].bytes.start)));
            return;
        }
        let Some((result, landed)) = drag.drop.and_then(|drop| dropped(&drag.source, &drag.note, &drag.rows, &drag.moving, drop, drag.media_width)) else {
            return;
        };
        editor.clear_block_selection();
        if commit_source(&text, &result, Some(landed.end.min(result.len()))) {
            let model = editor.document_model();
            let _guard = DocumentModelGuard::push(model.clone());
            let moved = model.ast().blocks.iter()
                .filter(|b| landed.start <= b.bytes.start && b.bytes.end <= landed.end)
                .map(|b| b.bytes.clone())
                .collect();
            self.setHidden(true);
            editor.select_blocks(&model.source, moved);
        }
    }
}

fn block_drop_line(drop: BlockDrop, rows: &[note_blocks::Row], boxes: &[Option<BlockBox>], width: f64) -> Option<NSRect> {
    match drop {
        BlockDrop::Before(target) => {
            let y = match boxes.get(target).copied().flatten() {
                Some(outline) => outline.rect.origin.y - 4.0,
                None => boxes.iter().flatten().map(|b| b.rect.origin.y + b.rect.size.height).fold(0.0, f64::max) + 4.0,
            };
            Some(NSRect::new(NSPoint::new(EDITOR_INSET, y), NSSize::new(width - 2.0 * EDITOR_INSET, 2.0)))
        }
        BlockDrop::Beside(media, placement) => boxes[media].map(|outline| {
            let x = if placement == Placement::Left { outline.rect.origin.x + outline.rect.size.width + COLUMN_GAP / 2.0 } else { outline.rect.origin.x - 5.0 };
            NSRect::new(NSPoint::new(x - 1.0, outline.rect.origin.y), NSSize::new(2.0, outline.rect.size.height))
        }),
        BlockDrop::Column(media, at) => rows.iter().find(|row| row.media == media).and_then(|row| {
            let column = boxes[row.side.start]?.rect;
            let y = if at < row.side.end {
                boxes[at]?.rect.origin.y - 4.0
            } else {
                let last = boxes[row.side.end - 1]?.rect;
                last.origin.y + last.size.height + 4.0
            };
            Some(NSRect::new(NSPoint::new(column.origin.x, y), NSSize::new(column.size.width, 2.0)))
        }),
    }
}

#[cfg(test)]
mod block_tests {
    use super::*;

    const IMAGE: &str = "![그림](<a.png> \"stology:width=200;x=0.000;wrap=0\")";

    fn outline(x: f64, y: f64, width: f64, height: f64) -> Option<BlockBox> {
        Some(BlockBox { rect: NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)), line: height.min(24.0) })
    }

    #[test]
    fn note_structure_reads_the_blocks_the_editor_draws() {
        use note_blocks::Kind;
        let source = format!("# 제목\n{IMAGE}\n\n문장 안의 ![그림](a.png) 링크\n- 항목\n\n---\n| 가 |\n| --- |\n| 1 |\n\n```rs\n![코드](a.png)\n```\n");
        let note = note_structure(&source);
        assert_eq!(
            note.iter().map(|b| b.kind).collect::<Vec<_>>(),
            [Kind::Text, Kind::Image, Kind::Text, Kind::Item, Kind::Blank, Kind::Rule, Kind::Table, Kind::Code],
            "an image inside a sentence or a code block is not an attachment block"
        );
        assert_eq!(note.iter().map(|b| b.bytes.len()).sum::<usize>(), source.len());
        assert!(source[note[1].bytes.clone()].ends_with(")\n\n") && source[note[6].bytes.clone()].ends_with("| 1 |\n\n"));
    }

    #[test]
    fn only_an_unfinished_fence_at_the_end_blocks_moves() {
        for fence in ["~~~", "```"] {
            for newline in ["\n", "\r\n"] {
                for raw in [
                    "> ~~~rust\n> 닫힘\n> ~~~",
                    "> ~~~rust\n> 닫힘\n> ~~~\n\n뒤1\n뒤2",
                    "> ~~~rust\n> 인용 끝\n\n뒤1\n뒤2",
                    "- 항목\n  ~~~rust\n  ~~~",
                    "1. 위\n   1. 항목\n       ~~~rust\n      코드\n      ~~~",
                    "~~~\n~~~",
                ] {
                    let source = raw.replace("~~~", fence).replace('\n', newline);
                    let model = DocumentModel::new_ephemeral(&source);
                    assert_eq!(unclosed_code(&model), None, "{source:?}");
                }
                for raw in ["~~~", "~~~rust\n", "~~~rust\n예시", "~~~\n    ~~~\n", "> ~~~rust\n> 예시"] {
                    let source = format!("> ~~~rust\n> 닫힘\n> ~~~\n{raw}")
                        .replace("~~~", fence).replace('\n', newline);
                    let model = DocumentModel::new_ephemeral(&source);
                    assert_eq!(unclosed_code(&model), Some(1), "{source:?}");
                }
            }
        }
    }

    #[test]
    fn placement_is_stored_in_the_existing_image_and_table_metadata() {
        let source = format!("{IMAGE}\n\n| 가 | 나 |\n| --- | --- |\n| 1 | 2 |\n");
        let (note, rows) = note_rows(&source);
        assert!(rows.iter().all(|row| row.placement == Placement::Full && row.side.is_empty()));
        let right = with_placement(&source, &note[0], Placement::Right, 200.0).unwrap();
        assert!(right.starts_with("![그림](<a.png> \"stology:width=200;x=1.000;wrap=1\")\n\n| 가 |"), "{right}");
        let (note, rows) = note_rows(&right);
        // The right-hand image takes the table as its side block.
        assert_eq!(rows, [note_blocks::Row { media: 0, side: 1..2, placement: Placement::Right }]);
        let table = with_placement(&right, &note[1], Placement::Right, 0.0).unwrap();
        assert!(table.contains("| <!--stology-grid {\"side\":\"right\",\"wrap\":true}-->가 | 나 |"), "{table}");
        let note = note_structure(&table);
        let left = with_placement(&table, &note[1], Placement::Left, 0.0).unwrap();
        assert!(left.contains("{\"wrap\":true}") && !left.contains("side"));
        let full = with_placement(&left, &note_structure(&left)[1], Placement::Full, 0.0).unwrap();
        assert_eq!(full, right, "the grid comment disappears with its last setting");
        // Older notes stored a free position: it only picks a side now.
        let legacy = image_edit::markdown::images("![a](a.png \"stology:width=90;x=0.640;wrap=1;y=30\")").remove(0);
        assert_eq!(image_edit::placement(&legacy), Placement::Right);
        assert_eq!(image_edit::placed(&legacy, 90.0, Placement::Right), "![a](<a.png> \"stology:width=90;x=1.000;wrap=1\")");
    }

    #[test]
    fn drops_land_between_rows_or_beside_an_attachment() {
        let source = format!("가\n{IMAGE}\n\n나\n다\n");
        let (note, rows) = note_rows(&source);
        // 가 / whole-row image / 나 / 다, stacked from y = 0.
        let boxes = [outline(25., 0., 700., 24.), outline(25., 40., 200., 120.), outline(25., 180., 700., 24.), outline(25., 220., 700., 24.)];
        let at = |x, y| block_drop(&note, &rows, &boxes, &[3], NSPoint::new(x, y));
        assert!(at(60., 5.) == Some(BlockDrop::Before(0)));
        assert!(at(60., 185.) == Some(BlockDrop::Before(2)));
        assert!(at(60., 235.).is_none() && at(60., 400.).is_none(), "dropping a block where it is does nothing");
        // The image's right edge and the empty space beyond it take a side block.
        assert!(at(215., 100.) == Some(BlockDrop::Beside(1, Placement::Left)));
        assert!(at(600., 100.) == Some(BlockDrop::Beside(1, Placement::Left)));
        assert!(at(30., 100.) == Some(BlockDrop::Beside(1, Placement::Right)));
        // The page margin and the image's top and bottom quarters stay boundaries.
        assert!(at(10., 100.) == Some(BlockDrop::Before(2)));
        assert!(at(215., 45.) == Some(BlockDrop::Before(1)));
        let (result, landed) = dropped(&source, &note, &rows, &[3], BlockDrop::Beside(1, Placement::Left), 200.0).unwrap();
        assert_eq!(result, format!("가\n{}\n\n다\n나\n", IMAGE.replace("wrap=0", "wrap=1")));
        assert_eq!(&result[landed], "다\n");
        // A block already after the attachment only needs the placement.
        let (result, landed) = dropped(&source, &note, &rows, &[2], BlockDrop::Beside(1, Placement::Right), 200.0).unwrap();
        assert_eq!(result, format!("가\n{}\n\n나\n다\n", IMAGE.replace("x=0.000;wrap=0", "x=1.000;wrap=1")));
        assert_eq!(&result[landed], "나\n");
        // A filled row keeps its side block unless the drop is on the image's own edge.
        let (note, rows) = note_rows(&result);
        let boxes = [outline(25., 0., 700., 24.), outline(400., 40., 200., 120.), outline(25., 40., 350., 24.), outline(25., 180., 700., 24.)];
        let at = |x, y| block_drop(&note, &rows, &boxes, &[3], NSPoint::new(x, y));
        assert!(at(700., 100.) == Some(BlockDrop::Before(3)) || at(700., 100.).is_none());
        assert!(at(590., 100.) == Some(BlockDrop::Beside(1, Placement::Left)));
    }
}
