// What typing does besides writing the character: pairs, wraps around a
// selection, shorthands, and the way back from each. Included in editor.rs.
// The rules themselves are in typing_rules.rs; this is where they meet the
// text view, its undo steps and its gates.

/// What the editor made of the last keys, until anything else happens. A
/// Backspace right after it gives the keys back as they were typed.
struct Converted {
    /// The caret and the length of the note right after the conversion.
    at: usize,
    length: usize,
    /// What the conversion wrote, and the keys it was made of.
    written: NSRange,
    typed: String,
}

/// A closer the editor wrote with its opener. The opener is counted from the
/// start of the note and the closer from its end: typing between the two
/// moves neither count.
struct Pair {
    open: usize,
    from_end: usize,
    opener: u16,
    closer: &'static str,
}

/// Spaces typed at the end of formatted text stand after its closing marks,
/// where Markdown wants them. The next word joins the format: the marks move
/// behind it.
#[derive(Clone)]
struct Join {
    /// The closing marks, as written.
    run: String,
    /// How many spaces stand after them.
    gap: usize,
}

/// The closing marks that begin at `caret`, the end of formatted text, and
/// the formats they close. Only Markdown's marks: a tag holds a space.
fn closing_run(source: &str, caret: usize) -> Option<(usize, Vec<Treatment>)> {
    if !source[caret..].starts_with(['*', '_', '~']) || source[..caret].ends_with(char::is_whitespace) {
        return None;
    }
    let marks: Vec<(Treatment, InlineSyntax)> = spans(source).into_iter()
        .filter(|span| matches!(span.treatment, Treatment::Bold | Treatment::Italic | Treatment::Strike) && !source[span.bytes.clone()].starts_with('<'))
        .filter_map(|span| inline_syntax_in(source, std::slice::from_ref(&span)).pop().map(|syntax| (span.treatment, syntax)))
        .collect();
    let (mut at, mut formats) = (caret, Vec::new());
    while let Some((format, mark)) = marks.iter().find(|(_, mark)| mark.content.end == at && mark.content.start < at) {
        formats.push(format.clone());
        at = mark.bytes.end;
    }
    (!formats.is_empty()).then_some((at, formats))
}

/// Markdown's marks have to hug their text, and whether they do depends on
/// the characters around them: `**중요(필수)**` is bold until a particle is
/// typed after it. Where `typed` at `caret` would undo a format that ends or
/// begins there, its marks are written as tags, which hold anywhere.
/// Returns what to replace, with what, and where the caret is afterwards.
fn kept_by_tags(source: &str, caret: usize, typed: &str) -> Option<(Range<usize>, String, usize)> {
    let marks = |c: char| matches!(c, '*' | '_' | '~');
    // A mark that is typed is the writer's own Markdown, still unfinished.
    if !(source[..caret].ends_with(marks) || source[caret..].starts_with(marks)) || typed.is_empty() || typed.contains(['\n', '\r']) || typed.chars().all(marks) {
        return None;
    }
    let (mut work, mut at) = (source.to_owned(), caret);
    for _ in 0..4 {
        let touching: Vec<Span> = spans(&work).into_iter()
            .filter(|span| matches!(span.treatment, Treatment::Bold | Treatment::Italic | Treatment::Strike))
            .filter(|span| !work[span.bytes.clone()].starts_with('<') && (span.bytes.end == at || span.bytes.start == at))
            .collect();
        if touching.is_empty() {
            break;
        }
        let mut written = work.clone();
        written.insert_str(at, typed);
        let after = spans(&written);
        let broken = touching.into_iter().find(|span| {
            let moved = if span.bytes.end == at { span.bytes.clone() } else { span.bytes.start + typed.len()..span.bytes.end + typed.len() };
            !after.iter().any(|other| other.treatment == span.treatment && other.bytes == moved)
        });
        let Some(span) = broken else { break };
        let Some(mark) = inline_syntax_in(&work, std::slice::from_ref(&span)).pop() else { break };
        let (open, close) = format_marks(&span.treatment)?[1];
        let tagged = format!("{open}{}{close}", &work[mark.content.clone()]);
        if span.bytes.end == at {
            at = span.bytes.start + tagged.len();
        }
        work.replace_range(span.bytes.clone(), &tagged);
    }
    if work == source {
        return None;
    }
    let same_head = source.bytes().zip(work.bytes()).take_while(|(a, b)| a == b).count();
    let mut head = same_head;
    while !source.is_char_boundary(head) {
        head -= 1;
    }
    let same_tail = source[head..].bytes().rev().zip(work[head..].bytes().rev()).take_while(|(a, b)| a == b).count();
    let mut tail = same_tail;
    while !source.is_char_boundary(source.len() - tail) {
        tail -= 1;
    }
    Some((head..source.len() - tail, work[head..work.len() - tail].to_owned(), at))
}

impl MarkdownEditor {
    /// The line of `***` or `___` the writer is typing right now. It is a
    /// rule once the caret leaves it: until then it may as well become the
    /// start of bold text or a blank to fill in, and stays as typed.
    unsafe fn rule_being_typed(&self, source: &str) -> Option<Range<usize>> {
        let line = self.ivars().typing_rule.get()?;
        let selection: NSRange = msg_send![self, selectedRange];
        let found = (selection.length == 0 && selection.location <= self.string().length()).then(|| {
            let caret = byte_for_utf16(source, selection.location);
            let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
            let end = source[caret..].find('\n').map_or(source.len(), |n| caret + n);
            (utf16_offset(source, start) == line && typing_rules::rule_marks_only(&source[start..end])).then_some(start..end)
        }).flatten();
        if found.is_none() {
            self.ivars().typing_rule.set(None);
        }
        found
    }

    /// `*` or `_` typed on a line of nothing else.
    unsafe fn note_rule_typed(&self, source: &str, caret: usize, typed: &str) {
        if !matches!(typed, "*" | "_") {
            return;
        }
        let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        let end = source[caret..].find('\n').map_or(source.len(), |n| caret + n);
        if typing_rules::rule_marks_only(&format!("{}{typed}{}", &source[start..caret], &source[caret..end])) {
            self.ivars().typing_rule.set(Some(utf16_offset(source, start)));
        }
    }

    /// The editor wrote `written` in place of the keys `typed`.
    unsafe fn remember_conversion(&self, written: NSRange, typed: String) {
        let caret: NSRange = msg_send![self, selectedRange];
        self.ivars().converted.replace(Some(Converted { at: caret.location, length: self.string().length(), written, typed }));
    }

    /// The conversion made by the key before this one, if nothing happened
    /// since.
    unsafe fn last_conversion(&self) -> Option<Converted> {
        let converted = self.ivars().converted.take()?;
        let selection: NSRange = msg_send![self, selectedRange];
        (selection.length == 0 && selection.location == converted.at && self.string().length() == converted.length).then_some(converted)
    }

    /// Backspace right after a conversion takes back the conversion, not the
    /// character: `→` is `->` again, as typed.
    unsafe fn revert_conversion(&self) -> bool {
        let Some(converted) = self.last_conversion() else { return false };
        self.breakUndoCoalescing();
        own_insert(self, &converted.typed, converted.written);
        self.breakUndoCoalescing();
        let caret: NSRange = msg_send![self, selectedRange];
        // The same keys are not converted a second time.
        self.ivars().kept_literal.set(Some((caret.location, self.string().length())));
        true
    }

    /// What was typed here was converted and taken back: it stays as typed.
    unsafe fn kept_as_typed(&self) -> bool {
        let caret: NSRange = msg_send![self, selectedRange];
        self.ivars().kept_literal.get() == Some((caret.location, self.string().length()))
    }

    /// The closers the editor wrote that the caret is still in front of,
    /// with where each stands. A pair the caret has left is forgotten: its
    /// closer is the writer's from then on.
    unsafe fn live_pairs(&self) -> Vec<usize> {
        if self.ivars().pairs.borrow().is_empty() {
            return Vec::new();
        }
        let string = self.string();
        let length = string.length();
        let selection: NSRange = msg_send![self, selectedRange];
        let mut pairs = self.ivars().pairs.borrow_mut();
        pairs.retain(|pair| {
            let Some(close) = length.checked_sub(pair.from_end) else { return false };
            selection.length == 0
                && pair.open < close
                && close < length
                && pair.open < selection.location
                && selection.location <= close
                && string.characterAtIndex(pair.open) == pair.opener
                && Some(string.characterAtIndex(close)) == pair.closer.encode_utf16().next()
        });
        pairs.iter().map(|pair| length - pair.from_end).collect()
    }

    /// A closer typed in front of the one the editor wrote steps over it.
    unsafe fn type_over_closer(&self, typed: &str) -> bool {
        let selection: NSRange = msg_send![self, selectedRange];
        let closers = self.live_pairs();
        let Some(index) = closers.iter().position(|close| *close == selection.location) else { return false };
        if self.ivars().pairs.borrow()[index].closer != typed {
            return false;
        }
        self.ivars().pairs.borrow_mut().remove(index);
        let _own = OwnEdit::begin();
        self.setSelectedRange(NSRange::new(selection.location + 1, 0));
        true
    }

    /// An opening bracket or quote brings its closer, and the caret stays
    /// between the two.
    unsafe fn open_pair(&self, value: &AnyObject, typed: &str, range: NSRange) -> bool {
        let selection: NSRange = msg_send![self, selectedRange];
        let close = {
            let model = self.document_model();
            let Some(close) = typing_rules::paired(&model.source, model.offsets.byte_for_utf16(selection.location), typed) else { return false };
            close
        };
        let _: () = msg_send![super(self), insertText:value, replacementRange:range];
        let after: NSRange = msg_send![self, selectedRange];
        let string = self.string();
        if after.length != 0 || after.location == 0 || Some(string.characterAtIndex(after.location - 1)) != typed.encode_utf16().next() {
            return true;
        }
        {
            let _own = OwnEdit::begin();
            let _: () = msg_send![super(self), insertText:&*NSString::from_str(close), replacementRange:NSRange::new(after.location, 0)];
            self.setSelectedRange(after);
        }
        let length = self.string().length();
        self.live_pairs();
        self.ivars().pairs.borrow_mut().push(Pair {
            open: after.location - 1,
            from_end: length - after.location,
            opener: typed.encode_utf16().next().unwrap_or(0),
            closer: close,
        });
        true
    }

    /// Backspace between a pair the editor wrote, with nothing in it yet,
    /// takes both away.
    unsafe fn delete_pair(&self) -> bool {
        let selection: NSRange = msg_send![self, selectedRange];
        let closers = self.live_pairs();
        let Some(index) = closers.iter().position(|close| *close == selection.location) else { return false };
        if self.ivars().pairs.borrow()[index].open + 1 != selection.location {
            return false;
        }
        self.ivars().pairs.borrow_mut().remove(index);
        own_insert(self, "", NSRange::new(selection.location - 1, 2));
        true
    }

    /// The closer the editor wrote stands right at the caret.
    unsafe fn closer_at_caret(&self) -> bool {
        let selection: NSRange = msg_send![self, selectedRange];
        self.live_pairs().contains(&selection.location)
    }

    /// A mark, bracket or quote typed over a selection goes around it. The
    /// text stays selected, so a second `*` makes italic text bold.
    unsafe fn wrap_selection(&self, typed: &str, selection: NSRange) -> bool {
        let Some((open, close, inline)) = typing_rules::wrapping(typed) else { return false };
        if self.selectedRanges().count() != 1 {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let mut bytes = model.offsets.byte_for_utf16(selection.location)..model.offsets.byte_for_utf16(selection.location + selection.length);
        if inline {
            // Marks hug their text: spaces at the ends stay outside.
            let chosen = &source[bytes.clone()];
            let lead = chosen.len() - chosen.trim_start_matches([' ', '\t']).len();
            bytes = bytes.start + lead..bytes.start + lead + chosen.trim_matches([' ', '\t']).len();
        }
        let chosen = &source[bytes.clone()];
        if chosen.trim().is_empty() || (inline && chosen.contains(['\n', '\r'])) {
            return false;
        }
        let fixed = spans(&source).iter().any(|span| {
            let literal = match span.treatment {
                Treatment::Table | Treatment::Image | Treatment::Rule => true,
                Treatment::CodeBlock | Treatment::Code => inline,
                _ => false,
            };
            literal && span.bytes.start < bytes.end && bytes.start < span.bytes.end
        });
        if fixed {
            return false;
        }
        self.breakUndoCoalescing();
        apply_source_edit(self, markdown_shortcuts::Edit {
            selection: bytes.start + open.len()..bytes.end + open.len(),
            replacement: format!("{open}{chosen}{close}"),
            range: bytes,
        });
        self.breakUndoCoalescing();
        true
    }

    /// The shorthands of one typed character with only a caret: a task box,
    /// highlighted text, and marks that would not hug their text.
    unsafe fn typed_shorthand(&self, source: &str, caret: usize, typed: &str) -> bool {
        let literal = |range: &Range<usize>| spans(source).iter().any(|span| {
            matches!(span.treatment, Treatment::CodeBlock | Treatment::Code | Treatment::Table | Treatment::Image)
                && span.bytes.start < range.end.max(range.start + 1)
                && range.start < span.bytes.end
        });
        let convert = |range: Range<usize>, replacement: String| {
            let keys = format!("{}{typed}", &source[range.clone()]);
            let written = NSRange::new(utf16_offset(source, range.start), replacement.encode_utf16().count());
            self.breakUndoCoalescing();
            own_insert(self, &replacement, utf16_range(source, range));
            self.breakUndoCoalescing();
            self.remember_conversion(written, keys);
            true
        };
        if typed == " " {
            if let Some((range, replacement)) = typing_rules::typed_task(source, caret).filter(|(range, _)| !literal(range)) {
                return convert(range, replacement);
            }
        }
        if let Some((all, inner)) = typing_rules::closed_by(source, caret, typed).filter(|(all, _)| !literal(all)) {
            let kind = match typed {
                "*" => Treatment::Bold,
                "~" => Treatment::Strike,
                _ => Treatment::Highlight,
            };
            // Markdown writes bold and struck text itself wherever its marks
            // hug the text; highlighted text has no Markdown.
            let mut written = source.to_owned();
            written.insert_str(caret, typed);
            let formatted = kind != Treatment::Highlight
                && spans(&written).iter().any(|span| span.treatment == kind && span.bytes == (all.start..caret + typed.len()));
            if !formatted {
                let (open, close) = format_marks(&kind).map_or(("", ""), |marks| marks[1]);
                return convert(all, format!("{open}{}{close}", &source[inner]));
            }
        }
        if let Some((range, replacement, at)) = kept_by_tags(source, caret, typed) {
            let mut result = source.to_owned();
            result.replace_range(range.clone(), &replacement);
            {
                let _own = OwnEdit::begin();
                own_insert(self, &replacement, utf16_range(source, range));
                self.setSelectedRange(NSRange::new(utf16_offset(&result, at), 0));
            }
            // The character itself is typed where the caret is now.
            let now: NSRange = msg_send![self, selectedRange];
            let _: () = msg_send![super(self), insertText:&*NSString::from_str(typed), replacementRange:now];
            return true;
        }
        false
    }

    /// A Space at the end of formatted text. `**굵게 **` is no bold in
    /// Markdown, and its marks would show until the next word is typed: the
    /// space is written after the closing marks, and the format waits for
    /// the word.
    unsafe fn space_after_format(&self, source: &str, caret: usize) -> bool {
        let Some((end, formats)) = closing_run(source, caret) else { return false };
        let run = source[caret..end].to_owned();
        let at = utf16_offset(source, end);
        {
            let _own = OwnEdit::begin();
            let _: () = msg_send![super(self), insertText:&*NSString::from_str(" "), replacementRange:NSRange::new(at, 0)];
            self.setSelectedRange(NSRange::new(at + 1, 0));
        }
        self.ivars().pending_format.replace(Some(PendingFormat { at: at + 1, length: self.string().length(), formats, join: Some(Join { run, gap: 1 }) }));
        follow_typing_attributes(self);
        true
    }

    /// Text typed where a format waits behind its closing marks (see
    /// `space_after_format`): more spaces wait with it, and a word goes
    /// inside the marks together with the spaces before it.
    unsafe fn insert_joined(&self, typed: &str, range: NSRange, composing: bool, formats: &[Treatment], join: &Join) -> bool {
        let rearm = |gap: usize| {
            let caret: NSRange = msg_send![self, selectedRange];
            self.ivars().pending_format.replace(Some(PendingFormat {
                at: caret.location,
                length: self.string().length(),
                formats: formats.to_vec(),
                join: Some(Join { run: join.run.clone(), gap }),
            }));
        };
        if typed.chars().all(|c| c == ' ') {
            let _own = OwnEdit::begin();
            let _: () = msg_send![super(self), insertText:&*NSString::from_str(typed), replacementRange:range];
            rearm(join.gap + typed.len());
            return true;
        }
        let _own = OwnEdit::begin();
        // A syllable an input method was composing is written first, where
        // it stands; then it is moved inside with the spaces.
        let _: () = msg_send![super(self), insertText:&*NSString::from_str(typed), replacementRange:range];
        let source = self.string().to_string();
        let caret: NSRange = msg_send![self, selectedRange];
        let end = byte_for_utf16(&source, caret.location);
        let tail = format!("{}{}{typed}", join.run, " ".repeat(join.gap));
        let _ = composing;
        if caret.length != 0 || !source[..end].ends_with(&tail) {
            return true;
        }
        let start = end - tail.len();
        let moved = format!("{}{typed}{}", " ".repeat(join.gap), join.run);
        let _: () = msg_send![super(self), insertText:&*NSString::from_str(&moved), replacementRange:utf16_range(&source, start..end)];
        self.setSelectedRange(NSRange::new(utf16_offset(&source, start) + join.gap + typed.encode_utf16().count(), 0));
        true
    }

    /// A web address pasted over selected words links them to it. The
    /// address replaces the words only where a link cannot be: over another
    /// address, across lines, in code and in tables.
    unsafe fn paste_link(&self) -> bool {
        if !self.isEditable() || self.raw() || self.selectedRanges().count() != 1 {
            return false;
        }
        let marked: bool = msg_send![self, hasMarkedText];
        let selection: NSRange = msg_send![self, selectedRange];
        if marked || selection.length == 0 {
            return false;
        }
        let board = NSPasteboard::generalPasteboard();
        let Some(pasted) = board.stringForType(NSPasteboardTypeString) else { return false };
        let pasted = pasted.to_string();
        let Some(address) = typing_rules::address(&pasted) else { return false };
        let model = self.document_model();
        let source = &*model.source;
        let bytes = model.offsets.byte_for_utf16(selection.location)
            ..model.offsets.byte_for_utf16(selection.location + selection.length);
        let chosen = &source[bytes.clone()];
        if chosen.contains(['\r', '\n']) || typing_rules::address(chosen).is_some() {
            return false;
        }
        if model.ast().spans.iter().any(|span| {
            matches!(span.treatment, Treatment::CodeBlock | Treatment::Code | Treatment::Table | Treatment::Link(_) | Treatment::Image)
                && span.bytes.start < bytes.end
                && bytes.start < span.bytes.end
        }) {
            return false;
        }
        // Preserve valid URLs verbatim (including nested parentheses).
        // An unmatched ')' would expose the rest of the URL as prose.
        let balance = address.bytes().try_fold(0usize, |depth, byte| match byte {
            b'(' => Some(depth + 1),
            b')' => depth.checked_sub(1),
            _ => Some(depth),
        });
        let escaped;
        let address = if balance == Some(0) {
            address
        } else {
            let Some(url) = link_address(address) else { return false };
            escaped = url;
            &escaped
        };
        let Some(mut edit) = markdown_shortcuts::wrap(source, bytes, "[", &format!("]({address})")) else { return false };
        let end = edit.range.start + edit.replacement.len();
        edit.selection = end..end;
        self.breakUndoCoalescing();
        apply_source_edit(self, edit);
        self.breakUndoCoalescing();
        notice("선택한 글자에 링크를 걸었습니다 · 주소 그대로 붙이려면 ⇧⌘V");
        true
    }

    /// Tab where a paragraph begins would make it an indented code block in
    /// Markdown. A paragraph is not indented; the key is said to do nothing.
    unsafe fn tab_before_paragraph(&self) -> bool {
        let marked: bool = msg_send![self, hasMarkedText];
        let selection: NSRange = msg_send![self, selectedRange];
        if marked || selection.length != 0 || !self.isEditable() {
            return false;
        }
        let model = self.document_model();
        let source = &*model.source;
        let caret = model.offsets.byte_for_utf16(selection.location);
        let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        if !source[start..caret].chars().all(|c| c == ' ' || c == '\t') {
            return false;
        }
        notice("문단 앞에서는 들여쓰지 않습니다 · 목록에서는 Tab으로 단계를 바꿉니다");
        true
    }

    /// The line that is being written stays clear of the foot of the window.
    /// AppKit scrolls a caret into view and no further, so a long note would
    /// be written on the last line the window shows.
    unsafe fn keep_caret_off_the_floor(&self) {
        let selection: NSRange = msg_send![self, selectedRange];
        let length = self.string().length();
        if selection.length > 0 || length == 0 || self.enclosingScrollView().is_none() {
            return;
        }
        // The empty line that ends the note is laid out with the line above,
        // as the last row of its fragment.
        let Some(line) = layout_fragment_rect(self, selection.location.min(length - 1)) else { return };
        let visible = self.visibleRect();
        if visible.size.height < 4.0 * CARET_FLOOR {
            return;
        }
        let bottom = line.origin.y + line.size.height;
        let over = bottom - (visible.origin.y + visible.size.height - CARET_FLOOR);
        // Only a line at the foot is moved, and never a tall block as a whole.
        if over > 0.0 && over < visible.size.height / 2.0 {
            self.scrollPoint(NSPoint::new(visible.origin.x, visible.origin.y + over));
        }
    }
}
