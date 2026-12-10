// What a writer finds without knowing a shortcut: the menu a `/` opens and
// the bar over selected words. Both are views of the note that never take
// the keyboard: the note keeps it, so an input method goes on composing.

#[derive(Clone, Copy, PartialEq)]
enum QuickRun {
    /// A block of `markdown_shortcuts::block_edit`.
    Block(u8),
    Quote,
    Rule,
    Code,
    Table,
    Diagram,
}

struct QuickCommand {
    title: &'static str,
    /// What is typed or pressed for the same.
    hint: &'static str,
    words: &'static [&'static str],
    run: QuickRun,
}

const QUICK_COMMANDS: &[QuickCommand] = &[
    QuickCommand { title: "제목 1", hint: "#", words: &["h1", "heading", "title"], run: QuickRun::Block(1) },
    QuickCommand { title: "제목 2", hint: "##", words: &["h2", "heading"], run: QuickRun::Block(2) },
    QuickCommand { title: "제목 3", hint: "###", words: &["h3", "heading"], run: QuickRun::Block(3) },
    QuickCommand { title: "불릿 목록", hint: "-", words: &["목록", "글머리", "bullet", "list", "ul"], run: QuickRun::Block(5) },
    QuickCommand { title: "번호 목록", hint: "1.", words: &["목록", "number", "list", "ol"], run: QuickRun::Block(6) },
    QuickCommand { title: "체크리스트", hint: "[]", words: &["할 일", "할일", "todo", "task", "check"], run: QuickRun::Block(4) },
    QuickCommand { title: "인용", hint: ">", words: &["quote"], run: QuickRun::Quote },
    QuickCommand { title: "코드 블록", hint: "```", words: &["code"], run: QuickRun::Code },
    QuickCommand { title: "표", hint: "⌘⇧A", words: &["table"], run: QuickRun::Table },
    QuickCommand { title: "구분선", hint: "---", words: &["선", "rule", "divider", "line", "hr"], run: QuickRun::Rule },
    QuickCommand { title: "다이어그램", hint: "⌘⇧D", words: &["그림", "diagram", "draw"], run: QuickRun::Diagram },
];

const SLASH_ROW: f64 = 28.0;
const SLASH_WIDTH: f64 = 228.0;
const SLASH_EDGE: f64 = 5.0;
/// The longest word a writer types to find a command.
const SLASH_QUERY: usize = 12;

struct SlashMenuState {
    text: Weak<NSTextView>,
    /// The commands listed, as places in `QUICK_COMMANDS`.
    rows: RefCell<Vec<usize>>,
    chosen: std::cell::Cell<usize>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologySlashMenu"]
    #[thread_kind = MainThreadOnly]
    #[ivars = SlashMenuState]
    struct SlashMenu;
    unsafe impl NSObjectProtocol for SlashMenu {}
    impl SlashMenu {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) { unsafe {
            let panel = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(objc2_foundation::NSInsetRect(self.bounds(), 0.5, 0.5), 8.0, 8.0);
            NSColor::whiteColor().setFill();
            panel.fill();
            NSColor::colorWithSRGBRed_green_blue_alpha(0.78, 0.80, 0.90, 1.0).setStroke();
            panel.setLineWidth(1.0);
            panel.stroke();
            let title = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[&*crate::font::regular(13.0) as &AnyObject, &*ink() as &AnyObject]);
            let hint_ink = NSColor::colorWithSRGBRed_green_blue_alpha(0.40, 0.42, 0.50, 1.0);
            let hint = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[&*crate::font::regular(11.5) as &AnyObject, &*hint_ink as &AnyObject]);
            for (row, command) in self.ivars().rows.borrow().iter().enumerate() {
                let top = SLASH_EDGE + row as f64 * SLASH_ROW;
                if row == self.ivars().chosen.get() {
                    NSColor::colorWithSRGBRed_green_blue_alpha(0.91, 0.92, 0.98, 1.0).setFill();
                    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(NSRect::new(NSPoint::new(SLASH_EDGE, top), NSSize::new(SLASH_WIDTH - 2.0 * SLASH_EDGE, SLASH_ROW)), 5.0, 5.0).fill();
                }
                let command = &QUICK_COMMANDS[*command];
                NSString::from_str(command.title).drawAtPoint_withAttributes(NSPoint::new(SLASH_EDGE + 9.0, top + 6.0), Some(&title));
                let label = NSString::from_str(command.hint);
                let width = label.sizeWithAttributes(Some(&hint)).width;
                label.drawAtPoint_withAttributes(NSPoint::new(SLASH_WIDTH - SLASH_EDGE - 9.0 - width, top + 7.5), Some(&hint));
            }
        }}
        // A click on a row is that command; one anywhere on the menu is not
        // a click in the note under it.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) { guarded((), || unsafe {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let row = ((point.y - SLASH_EDGE) / SLASH_ROW).floor();
            if row < 0.0 || row as usize >= self.ivars().rows.borrow().len() {
                return;
            }
            self.ivars().chosen.set(row as usize);
            if let Some(editor) = self.ivars().text.load().and_then(|text| text.downcast::<MarkdownEditor>().ok()) {
                editor.slash_run();
            }
        })}
    }
);

const FORMAT_BAR_BUTTON: f64 = 30.0;
/// The formats of the bar with the symbol and the words of each button.
const FORMAT_BAR: [(&str, &str); 7] = [
    ("bold", "굵게 ⌘B"),
    ("italic", "기울임 ⌘I"),
    ("underline", "밑줄 ⌘U"),
    ("strikethrough", "취소선 ⌘⇧S"),
    ("chevron.left.forwardslash.chevron.right", "인라인 코드 ⌘⇧E"),
    ("highlighter", "형광펜 ⌘⇧H"),
    ("link", "링크 ⌘K"),
];

define_class!(
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyFormatBar"]
    #[thread_kind = MainThreadOnly]
    struct FormatBar;
    unsafe impl NSObjectProtocol for FormatBar {}
    impl FormatBar {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let panel = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(objc2_foundation::NSInsetRect(self.bounds(), 0.5, 0.5), 8.0, 8.0);
            NSColor::whiteColor().setFill();
            panel.fill();
            NSColor::colorWithSRGBRed_green_blue_alpha(0.78, 0.80, 0.90, 1.0).setStroke();
            panel.setLineWidth(1.0);
            panel.stroke();
        }
        // A click between two buttons is not a click in the note under it.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}
    }
);

impl FormatBar {
    unsafe fn new(editor: &MarkdownEditor) -> Retained<Self> {
        let mtm = editor.mtm();
        let size = NSSize::new(FORMAT_BAR.len() as f64 * FORMAT_BAR_BUTTON + 8.0, 32.0);
        let bar: Retained<Self> = msg_send![FormatBar::alloc(mtm), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), size)];
        for (index, (symbol, words)) in FORMAT_BAR.iter().enumerate() {
            let button = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::new(NSPoint::new(4.0 + index as f64 * FORMAT_BAR_BUTTON, 3.0), NSSize::new(FORMAT_BAR_BUTTON, 26.0)));
            button.setBordered(false);
            button.setTitle(&NSString::new());
            let label = NSString::from_str(words);
            button.setImage(NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&label)).as_deref());
            button.setToolTip(Some(&label));
            button.setAccessibilityLabel(Some(&label));
            button.setTag(index as isize);
            // The note keeps the keyboard and its selection.
            button.setRefusesFirstResponder(true);
            button.setTarget(Some(editor));
            button.setAction(Some(sel!(formatFromBar:)));
            bar.addSubview(&button);
        }
        bar.setHidden(true);
        bar
    }
}

impl MarkdownEditor {
    unsafe fn slash_menu(&self) -> Option<Retained<SlashMenu>> {
        self.subviews().into_iter().find_map(|view| view.downcast::<SlashMenu>().ok())
    }

    /// The menu is open.
    unsafe fn slash_open(&self) -> bool {
        self.ivars().slash.get().is_some()
    }

    unsafe fn slash_close(&self) {
        self.ivars().slash.set(None);
        if let Some(menu) = self.slash_menu().filter(|menu| !menu.isHidden()) {
            menu.setHidden(true);
        }
    }

    /// A `/` typed at `caret` opens the menu where a line starts or a space
    /// stands before it: `1/2`, `그리고/또는` and an address open nothing.
    /// Not in code or a table, and not in a paste. The menu opens once the
    /// character is written (`slash_follow`).
    unsafe fn note_slash_typed(&self, source: &str, caret: usize, typed: &str) {
        if typed != "/" || self.raw() || !self.isEditable() || self.ivars().pasting.get() {
            return;
        }
        let line = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        let before = &source[line..caret];
        if !(before.trim().is_empty() || before.ends_with(' ')) {
            return;
        }
        if spans(source).iter().any(|span| matches!(span.treatment, Treatment::CodeBlock | Treatment::Code | Treatment::Table) && span.bytes.start <= caret && caret <= span.bytes.end) {
            return;
        }
        self.ivars().slash_wanted.set(Some(utf16_offset(source, caret)));
    }

    /// What is typed behind the `/` so far, a syllable still being composed
    /// too: `None` once the caret has left it or it is no word to look for.
    unsafe fn slash_query(&self) -> Option<String> {
        let at = self.ivars().slash.get()?;
        let string = self.string();
        let selection: NSRange = msg_send![self, selectedRange];
        let marked: NSRange = msg_send![self, markedRange];
        let composing: bool = msg_send![self, hasMarkedText];
        let caret = if composing { marked.location + marked.length } else { selection.location };
        if (selection.length > 0 && !composing) || caret <= at || caret > string.length() || caret - at > SLASH_QUERY + 1 || !editor_focused(self) {
            return None;
        }
        let typed = string.substringWithRange(NSRange::new(at, caret - at)).to_string();
        let query = typed.strip_prefix('/')?;
        (!query.contains(char::is_whitespace)).then(|| query.to_owned())
    }

    /// Show the commands that begin with what is typed, under the `/`, or
    /// put the menu away. Called after every change of the text, of the
    /// syllable being composed and of the selection.
    unsafe fn slash_follow(&self) {
        if let Some(at) = self.ivars().slash_wanted.take() {
            let written = at < self.string().length() && self.string().characterAtIndex(at) == '/' as u16;
            self.ivars().slash.set(written.then_some(at));
        }
        let Some(at) = self.ivars().slash.get() else { return };
        let source = self.string().to_string();
        let query = self.slash_query();
        // Nothing else is written on the line: a rule takes all of it.
        let line_empty = query.as_ref().is_some_and(|query| {
            let slash = byte_for_utf16(&source, at);
            let start = source[..slash].rfind('\n').map_or(0, |n| n + 1);
            let after = (slash + 1 + query.len()).min(source.len());
            let end = source[after..].find('\n').map_or(source.len(), |n| after + n);
            source[start..slash].trim().is_empty() && source[after..end].trim().is_empty()
        });
        let rows: Vec<usize> = match query {
            Some(query) => QUICK_COMMANDS.iter().enumerate()
                .filter(|(_, command)| match command.run {
                    QuickRun::Diagram => self.ivars().create_diagram.get().is_some(),
                    // A rule is a line of its own.
                    QuickRun::Rule => line_empty,
                    _ => true,
                })
                .filter(|(_, command)| std::iter::once(&command.title).chain(command.words).any(|word| typing_rules::begins_with_typed(word, &query)))
                .map(|(index, _)| index)
                .collect(),
            None => Vec::new(),
        };
        let Some(window) = self.window().filter(|_| !rows.is_empty()) else { return self.slash_close() };
        let screen: NSRect = msg_send![self, firstRectForCharacterRange: NSRange::new(at, 0), actualRange: std::ptr::null_mut::<NSRange>()];
        if screen.size.height <= 0.0 {
            return self.slash_close();
        }
        let line = self.convertRect_fromView(window.convertRectFromScreen(screen), None);
        let size = NSSize::new(SLASH_WIDTH, rows.len() as f64 * SLASH_ROW + 2.0 * SLASH_EDGE);
        let visible = self.visibleRect();
        // Under the line, or over it where the window ends below.
        let below = line.origin.y + line.size.height + 4.0;
        let fits = below + size.height <= visible.origin.y + visible.size.height;
        let y = if fits || line.origin.y - 4.0 - size.height < visible.origin.y { below } else { line.origin.y - 4.0 - size.height };
        let x = line.origin.x.min(self.bounds().size.width - EDITOR_INSET - size.width).max(EDITOR_INSET);
        let menu = self.slash_menu().unwrap_or_else(|| {
            let state = SlashMenuState { text: Weak::new(self), rows: RefCell::new(Vec::new()), chosen: std::cell::Cell::new(0) };
            let menu: Retained<SlashMenu> = msg_send![super(SlashMenu::alloc(self.mtm()).set_ivars(state)), initWithFrame: NSRect::new(NSPoint::new(x, y), size)];
            menu.setAccessibilityLabel(Some(&NSString::from_str("블록 삽입 메뉴")));
            menu
        });
        // The command chosen stays chosen while it is still listed.
        let kept = menu.ivars().rows.borrow().get(menu.ivars().chosen.get()).and_then(|chosen| rows.iter().position(|row| row == chosen));
        menu.ivars().chosen.set(kept.unwrap_or(0));
        menu.ivars().rows.replace(rows);
        menu.setFrame(NSRect::new(NSPoint::new(x, y), size));
        menu.setHidden(false);
        menu.setNeedsDisplay(true);
        // Tables and pictures are put back on every pass: the menu goes on top.
        self.addSubview(&menu);
    }

    /// The keys of an open menu: up and down choose, Enter and Tab run the
    /// command chosen, Escape puts the menu away and leaves what was typed.
    /// An input method has written its syllable before any of them arrives.
    unsafe fn slash_command(&self, command: objc2::runtime::Sel) -> bool {
        if !self.slash_open() {
            return false;
        }
        let Some(menu) = self.slash_menu().filter(|menu| !menu.isHidden()) else {
            self.slash_close();
            return false;
        };
        let count = menu.ivars().rows.borrow().len();
        let chosen = menu.ivars().chosen.get();
        if command == sel!(moveDown:) || command == sel!(moveUp:) {
            let step = if command == sel!(moveDown:) { 1 } else { count - 1 };
            menu.ivars().chosen.set((chosen + step) % count);
            menu.setNeedsDisplay(true);
            true
        } else if command == sel!(insertNewline:) || command == sel!(insertTab:) {
            self.slash_run();
            true
        } else if command == sel!(cancelOperation:) || command == sel!(complete:) {
            self.slash_close();
            true
        } else {
            false
        }
    }

    /// Run the command chosen: what was typed for the menu goes, and the
    /// line becomes the block. One step to undo.
    unsafe fn slash_run(&self) {
        let chosen = self.slash_menu().and_then(|menu| menu.ivars().rows.borrow().get(menu.ivars().chosen.get()).copied());
        commit_composition(self);
        let Some((at, run)) = self.ivars().slash.get().zip(chosen.map(|chosen| QUICK_COMMANDS[chosen].run)) else { return self.slash_close() };
        let selection: NSRange = msg_send![self, selectedRange];
        self.slash_close();
        if selection.location <= at || self.string().characterAtIndex(at) != '/' as u16 {
            return;
        }
        let undo = self.undoManager();
        self.breakUndoCoalescing();
        if let Some(undo) = &undo { undo.beginUndoGrouping(); }
        {
            let _own = OwnEdit::begin();
            own_insert(self, "", NSRange::new(at, selection.location - at));
            self.setSelectedRange(NSRange::new(at, 0));
        }
        let source = self.string().to_string();
        let caret = byte_for_utf16(&source, at);
        let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        let end = source[caret..].find('\n').map_or(source.len(), |n| caret + n);
        match run {
            QuickRun::Block(kind) => {
                if let Some(edit) = markdown_shortcuts::block_edit(&source, caret..caret, kind) {
                    apply_source_edit(self, edit);
                }
            }
            QuickRun::Quote => {
                if !source[start..end].trim_start().starts_with('>') {
                    apply_source_edit(self, markdown_shortcuts::Edit { range: start..start, replacement: "> ".to_owned(), selection: caret + 2..caret + 2 });
                }
            }
            // Only a line with nothing written on it becomes a rule. The
            // caret goes to the line under it.
            QuickRun::Rule if source[start..end].trim().is_empty() => {
                let below = start + "---\n".len();
                apply_source_edit(self, markdown_shortcuts::Edit { range: start..end, replacement: "---\n".to_owned(), selection: below..below });
            }
            QuickRun::Rule => {}
            QuickRun::Code => { let _: () = msg_send![self, insertNoteCode: std::ptr::null::<AnyObject>()]; }
            QuickRun::Table => { let _: () = msg_send![self, insertNoteTable: std::ptr::null::<AnyObject>()]; }
            QuickRun::Diagram => {}
        }
        if let Some(undo) = &undo { undo.endUndoGrouping(); }
        self.breakUndoCoalescing();
        // The canvas opens once the note is as it stays.
        if run == QuickRun::Diagram {
            let _: () = msg_send![self, createNoteDiagram: std::ptr::null::<AnyObject>()];
        }
    }

    unsafe fn format_bar(&self) -> Option<Retained<FormatBar>> {
        self.subviews().into_iter().find_map(|view| view.downcast::<FormatBar>().ok())
    }

    /// The bar stands over selected words and is put away everywhere else:
    /// while the pointer is still selecting, in the source view, over code,
    /// and while blocks are selected.
    unsafe fn format_bar_follow(&self, selecting: bool) {
        let existing = self.format_bar();
        let put_away = |bar: Option<Retained<FormatBar>>| {
            if let Some(bar) = bar.filter(|bar| !bar.isHidden()) {
                bar.setHidden(true);
            }
        };
        let selection: NSRange = msg_send![self, selectedRange];
        let marked: bool = msg_send![self, hasMarkedText];
        let shown = !selecting && !marked && selection.length > 0 && self.selectedRanges().count() == 1
            && self.isEditable() && !self.raw() && editor_focused(self)
            && self.ivars().selected_blocks.borrow().1.is_empty();
        let Some(window) = self.window().filter(|_| shown) else { return put_away(existing) };
        let source = self.string().to_string();
        let bytes = byte_for_utf16(&source, selection.location)..byte_for_utf16(&source, selection.location + selection.length);
        let fixed = spans(&source).iter().any(|span| matches!(span.treatment, Treatment::CodeBlock | Treatment::Table) && span.bytes.start < bytes.end && bytes.start < span.bytes.end);
        if fixed || source[bytes].trim().is_empty() {
            return put_away(existing);
        }
        let rect_at = |location: usize| -> Option<NSRect> {
            let screen: NSRect = msg_send![self, firstRectForCharacterRange: NSRange::new(location, 0), actualRange: std::ptr::null_mut::<NSRange>()];
            (screen.size.height > 0.0).then(|| self.convertRect_fromView(window.convertRectFromScreen(screen), None))
        };
        let (Some(first), Some(last)) = (rect_at(selection.location), rect_at(selection.location + selection.length)) else { return put_away(existing) };
        let bar = existing.unwrap_or_else(|| FormatBar::new(self));
        let size = bar.frame().size;
        let visible = self.visibleRect();
        // Over the first line, or under the last one at the top of the window.
        let above = first.origin.y - size.height - 6.0;
        let y = if above >= visible.origin.y { above } else { last.origin.y + last.size.height + 6.0 };
        let x = first.origin.x.min(self.bounds().size.width - EDITOR_INSET - size.width).max(EDITOR_INSET);
        bar.setFrameOrigin(NSPoint::new(x, y));
        bar.setHidden(false);
        self.addSubview(&bar);
    }

    /// A button of the bar: the format its shortcut gives.
    unsafe fn format_from_bar(&self, sender: Option<&AnyObject>) {
        let Some(sender) = sender else { return };
        let tag: isize = msg_send![sender, tag];
        let kind = match tag {
            0 => Treatment::Bold,
            1 => Treatment::Italic,
            2 => Treatment::Underline,
            3 => Treatment::Strike,
            4 => Treatment::Code,
            5 => Treatment::Highlight,
            _ => {
                add_link(self);
                return;
            }
        };
        apply_inline_format(self, kind);
        self.format_bar_follow(false);
    }
}
