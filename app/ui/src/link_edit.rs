// The link the caret is in, and the small box under it. Markdown keeps the
// address of a link in the source and the note hides it: the box is where
// the address is seen, changed, opened or taken off the text.

/// An inline link `[label](address)` in the note.
#[derive(Clone, Debug, PartialEq)]
struct LinkSource {
    bytes: Range<usize>,
    label: Range<usize>,
    /// The address between the parentheses, without a title after it.
    address: Range<usize>,
    /// Markdown escapes and entities resolved, as on the clickable label.
    destination: String,
}

/// Where the label of an inline link ends: at the bracket that closes the
/// first one, right before the parenthesis.
fn link_label_end(raw: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut escaped = false;
    for (index, c) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && raw[index + 1..].starts_with('(') {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// The inline links among `spans`. A reference link keeps its address in
/// another line and is not one of them.
fn link_sources(source: &str, spans: &[Span]) -> Vec<LinkSource> {
    spans
        .iter()
        .filter_map(|span| {
            let Treatment::Link(destination) = &span.treatment else { return None };
            let raw = &source[span.bytes.clone()];
            if !raw.starts_with('[') || !raw.ends_with(')') {
                return None;
            }
            let end = link_label_end(raw)?;
            let target = span.bytes.start + end + 2..span.bytes.end - 1;
            let written = source.get(target.clone())?;
            let lead = written.len() - written.trim_start().len();
            let rest = &written[lead..];
            let length = if rest.starts_with('<') {
                rest.find('>').map_or(rest.len(), |at| at + 1)
            } else {
                rest.find(char::is_whitespace).unwrap_or(rest.len())
            };
            Some(LinkSource {
                bytes: span.bytes.clone(),
                label: span.bytes.start + 1..span.bytes.start + end,
                address: target.start + lead..target.start + lead + length,
                destination: destination.clone(),
            })
        })
        .collect()
}

const LINK_ADDRESS_HINT: &str = "주소는 https://·http://·mailto: 로 시작하거나 example.com 같은 도메인이어야 합니다";

/// What a writer types for an address, as the address a link needs: a domain
/// gets `https://` and a mail address `mailto:`. `None` for anything else.
fn link_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.chars().any(char::is_control) {
        return None;
    }
    let lower = typed.to_ascii_lowercase();
    let domain = |text: &str| {
        let host = text.split(['/', '?', '#']).next().unwrap_or("");
        let host = host
            .rsplit_once(':')
            .filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
            .map_or(host, |(host, _)| host);
        let labels: Vec<&str> = host.split('.').collect();
        // A file name has the shape of a domain; these endings are files.
        let file = labels.len() == 2 && host.len() == text.len()
            && ["md", "txt", "pdf", "png", "jpg", "jpeg", "gif", "svg", "html", "htm", "csv", "json", "zip", "docx", "ppt", "pptx", "xlsx", "hwp"]
                .contains(&labels[1].to_ascii_lowercase().as_str());
        labels.len() >= 2
            && !file
            && labels.iter().all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.chars().all(|c| c.is_alphanumeric() || c == '-')
            })
            && labels.last().is_some_and(|last| last.chars().count() >= 2 && last.chars().all(char::is_alphabetic))
    };
    let address = if ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme) && typed.len() > scheme.len())
    {
        typed.to_owned()
    } else if typed.contains(char::is_whitespace) {
        return None;
    } else if let Some((name, host)) = typed.split_once('@').filter(|(name, host)| !name.is_empty() && !name.contains('/') && domain(host) && !host.contains('/')) {
        format!("mailto:{name}@{host}")
    } else if domain(typed) {
        format!("https://{typed}")
    } else {
        return None;
    };
    Some(address.replace(' ', "%20").replace('(', "%28").replace(')', "%29"))
}

/// Plain web addresses in prose, excluding trailing punctuation. Notes can
/// contain Unicode paths. Chat stops at Korean particles attached to a URL.
pub(crate) fn bare_urls(text: &str, ascii_only: bool) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("://").map(|i| i + from) {
        let scheme = ["https", "http"].iter().find_map(|scheme| {
            let start = at.checked_sub(scheme.len()).filter(|start| *start >= from)?;
            (text.as_bytes()[start..at].eq_ignore_ascii_case(scheme.as_bytes()) && !text[..start].ends_with(char::is_alphanumeric)).then_some(start)
        });
        from = at + 3;
        let Some(start) = scheme else { continue };
        let rest = &text[from..];
        let mut end = from + rest.find(|c: char| {
            c.is_whitespace() || c.is_control() || (ascii_only && !c.is_ascii()) || matches!(c, '<' | '>' | '"' | '`')
        }).unwrap_or(rest.len());
        while end > from {
            let url = &text[start..end];
            let unpaired = |open: char, close: char| url.matches(close).count() > url.matches(open).count();
            let trailing = match url.as_bytes()[end - start - 1] {
                b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'*' | b'_' | b'~' => true,
                b')' => unpaired('(', ')'),
                b']' => unpaired('[', ']'),
                _ => false,
            };
            if !trailing { break }
            end -= 1;
        }
        if end > from {
            found.push(start..end);
            from = end;
        }
    }
    found
}

/// Whether an address is written out in full under one of `schemes`
/// (`"https://"`, `"mailto:"`), with something after the scheme.
pub(crate) fn written_as(address: &str, schemes: &[&str]) -> bool {
    let lower = address.trim().to_ascii_lowercase();
    schemes.iter().any(|scheme| lower.starts_with(scheme) && lower.len() > scheme.len())
}

/// Whether `열기` can open an address a link already holds. Only
/// one written out as a web or mail address: `script.py` or `v1.2.md` in a
/// link is a file beside the note, not a host to look up. AI answers open
/// web addresses only (`chat_rich_text.rs`).
fn opens(address: &str) -> bool {
    written_as(address, &["https://", "http://", "mailto:"])
}

pub fn set_web_link_opener(text: &NSTextView, open: fn(&NSURL) -> bool) {
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        editor.ivars().open_web_link.set(Some(open));
    }
}

const LINK_BOX_SIZE: NSSize = NSSize { width: 348.0, height: 34.0 };

/// The address stays editable in a narrow split view. Use the space
/// above the line when the box would fall below the viewport.
fn link_box_frame(visible: NSRect, line: NSRect) -> NSRect {
    let width = LINK_BOX_SIZE.width.min((visible.size.width - 12.0).max(160.0));
    let height = LINK_BOX_SIZE.height;
    let left = visible.origin.x + 6.0;
    let right = visible.origin.x + visible.size.width - 6.0;
    let x = line.origin.x.min(right - width).max(left);
    let below = line.origin.y + line.size.height + 4.0;
    let above = line.origin.y - height - 4.0;
    let y = if below + height > visible.origin.y + visible.size.height && above >= visible.origin.y {
        above
    } else {
        below
    };
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

#[test]
fn address_field_and_buttons_fit_next_to_the_caret() {
    for width in [240.0, 360.0, 760.0] {
        let area = NSRect::new(NSPoint::new(0., 640.), NSSize::new(width, 300.));
        for y in [640., 730., 920.] {
            let line = NSRect::new(NSPoint::new(width - 32., y), NSSize::new(1., 18.));
            let frame = link_box_frame(area, line);
            assert!(frame.origin.x >= 0. && frame.origin.x + frame.size.width <= width);
            assert!(frame.origin.y >= 640. && frame.origin.y + frame.size.height <= 940.);
            assert!(frame.origin.y >= y + 18. || frame.origin.y + frame.size.height <= y);
        }
    }
}

struct LinkBoxState {
    text: Weak<NSTextView>,
    /// The link shown, and the fingerprint of the note it was read from.
    link: RefCell<Option<(u64, LinkSource)>>,
    field: Retained<NSTextField>,
    open: Retained<NSButton>,
    remove: Retained<NSButton>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyLinkBox"]
    #[thread_kind = MainThreadOnly]
    #[ivars = LinkBoxState]
    struct LinkBox;
    unsafe impl NSObjectProtocol for LinkBox {}
    unsafe impl NSControlTextEditingDelegate for LinkBox {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        unsafe fn command(&self, _: &NSControl, _: &NSTextView, command: objc2::runtime::Sel) -> bool { guarded(false, || {
            if command == sel!(insertNewline:) {
                self.commit();
                true
            } else if command == sel!(cancelOperation:) {
                self.leave();
                true
            } else {
                false
            }
        })}
    }
    unsafe impl NSTextFieldDelegate for LinkBox {}
    impl LinkBox {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) { unsafe {
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(objc2_foundation::NSInsetRect(self.bounds(), 0.5, 0.5), 8.0, 8.0);
            NSColor::whiteColor().setFill();
            path.fill();
            crate::theme::hairline().setStroke();
            path.setLineWidth(1.0);
            path.stroke();
        }}
        #[unsafe(method(openLink:))]
        fn open_link(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe { self.open() }) }
        #[unsafe(method(removeLink:))]
        fn remove_link(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe { self.remove() }) }
        // A click on the box is not a click in the note under it.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}
    }
);

impl LinkBox {
    unsafe fn new(text: &NSTextView) -> Retained<Self> {
        let mtm = MainThreadMarker::new_unchecked();
        let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), NSRect::new(NSPoint::new(10.0, 7.0), NSSize::new(216.0, 20.0)));
        field.setFont(Some(&crate::font::regular(12.5)));
        field.setBezeled(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setPlaceholderString(Some(&NSString::from_str("https://")));
        field.setAccessibilityLabel(Some(&NSString::from_str("링크 주소")));
        if let Some(cell) = field.cell() {
            cell.setScrollable(true);
            cell.setWraps(false);
        }
        let button = |title: &str, x: f64, action: objc2::runtime::Sel| {
            let button = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::new(NSPoint::new(x, 5.0), NSSize::new(52.0, 24.0)));
            button.setTitle(&NSString::from_str(title));
            button.setBezelStyle(NSBezelStyle::Inline);
            button.setFont(Some(&crate::font::regular(12.0)));
            button.setAction(Some(action));
            button
        };
        let open = button("열기", 232.0, sel!(openLink:));
        let remove = button("해제", 288.0, sel!(removeLink:));
        remove.setAccessibilityLabel(Some(&NSString::from_str("링크 해제")));
        let allocated = Self::alloc(mtm).set_ivars(LinkBoxState {
            text: Weak::from_retained(&text.retain()),
            link: RefCell::new(None),
            field: field.clone(),
            open: open.clone(),
            remove: remove.clone(),
        });
        let view: Retained<Self> = msg_send![super(allocated), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), LINK_BOX_SIZE)];
        let delegate: &AnyObject = &view;
        let _: () = msg_send![&*field, setDelegate: delegate];
        for control in [&open, &remove] {
            control.setTarget(Some(delegate));
        }
        view.addSubview(&field);
        view.addSubview(&open);
        view.addSubview(&remove);
        view.setAccessibilityLabel(Some(&NSString::from_str("링크 편집")));
        view
    }

    /// The address as the writer reads it.
    fn shown(source: &str, link: &LinkSource) -> String {
        let written = &source[link.address.clone()];
        written.strip_prefix('<').and_then(|inner| inner.strip_suffix('>')).unwrap_or(written).to_owned()
    }

    /// The note and the link, while the note is still the one the link was
    /// read from.
    unsafe fn current(&self) -> Option<(Retained<NSTextView>, String, LinkSource)> {
        let text = self.ivars().text.load()?;
        let (mark, link) = self.ivars().link.borrow().clone()?;
        with_text_model(&text, |source| {
            (fingerprint_for(source) == mark && text.isEditable())
                .then(|| (text.clone(), source.to_owned(), link))
        })
    }

    unsafe fn editing(&self) -> bool {
        !self.isHidden() && self.ivars().field.currentEditor().is_some()
    }

    unsafe fn show(&self, mark: u64, source: &str, link: LinkSource, frame: NSRect) {
        let address = Self::shown(source, &link);
        self.ivars().field.setStringValue(&NSString::from_str(&address));
        self.ivars().open.setEnabled(opens(&link.destination));
        *self.ivars().link.borrow_mut() = Some((mark, link));
        let width = frame.size.width;
        if self.frame().size.width != width {
            self.ivars().field.setFrameSize(NSSize::new((width - 132.0).max(1.0), 20.0));
            self.ivars().open.setFrameOrigin(NSPoint::new(width - 116.0, 5.0));
            self.ivars().remove.setFrameOrigin(NSPoint::new(width - 60.0, 5.0));
        }
        self.setFrame(frame);
        self.setHidden(false);
    }

    unsafe fn put_away(&self) {
        *self.ivars().link.borrow_mut() = None;
        self.setHidden(true);
    }

    /// Give the keyboard back to the note.
    unsafe fn leave(&self) {
        let Some(text) = self.ivars().text.load() else { return };
        if let Some(window) = text.window() {
            window.makeFirstResponder(Some(&text));
        }
    }

    /// Enter in the address: write it into the link as one undo step.
    unsafe fn commit(&self) {
        let _keep_alive = Retained::retain(self as *const Self as *mut Self);
        let Some((text, source, link)) = self.current() else { return self.leave() };
        let typed = self.ivars().field.stringValue().to_string();
        let address = if typed.trim() == Self::shown(&source, &link) {
            None
        } else {
            match link_address(&typed) {
                Some(address) => Some(address),
                None => {
                    notice(LINK_ADDRESS_HINT);
                    return;
                }
            }
        };
        self.leave();
        if let Some(address) = address {
            let caret = link.label.end;
            apply_source_edit(&text, markdown_shortcuts::Edit { range: link.address.clone(), replacement: address, selection: caret..caret });
        }
    }

    unsafe fn open(&self) {
        let Some((text, _, link)) = self.current() else { return };
        if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
            editor.open_note_link(&link.destination);
        }
    }

    /// The label stays as text; the brackets and the address go.
    unsafe fn remove(&self) {
        let _keep_alive = Retained::retain(self as *const Self as *mut Self);
        let Some((text, source, link)) = self.current() else { return };
        let label = source[link.label.clone()].to_owned();
        let caret = link.bytes.start + label.len();
        self.leave();
        apply_source_edit(&text, markdown_shortcuts::Edit { range: link.bytes.clone(), replacement: label, selection: caret..caret });
    }
}

/// A link box that is put away. It stays among the note's views, unseen.
fn put_away_box(view: &NSView) -> bool {
    view.isHidden() && view.downcast_ref::<LinkBox>().is_some()
}

impl MarkdownEditor {
    /// Both a click and the link box follow the same parsed destination.
    unsafe fn open_note_link(&self, address: &str) {
        let address = address.trim();
        let opened = opens(address) && NSURL::URLWithString(&NSString::from_str(address)).is_some_and(|url| {
            if written_as(address, &["mailto:"]) {
                NSWorkspace::sharedWorkspace().openURL(&url)
            } else {
                self.ivars().open_web_link.get().is_some_and(|open| open(&url))
            }
        });
        if !opened {
            notice("이 주소는 열 수 없습니다");
        }
    }

    unsafe fn on_link_click(&self, link: &AnyObject, index: usize) {
        let marked: bool = msg_send![self, hasMarkedText];
        if self.raw() || marked {
            return;
        }
        if let Some(window) = self.window() {
            let flags = window.currentEvent().map_or(NSEventModifierFlags::empty(), |event| event.modifierFlags());
            // Shift extends the selection. Option puts the caret in the label.
            if flags.intersects(NSEventModifierFlags::Shift | NSEventModifierFlags::Option) {
                window.makeFirstResponder(Some(self));
                let anchor = if flags.contains(NSEventModifierFlags::Shift) {
                    let selected: NSRange = msg_send![self, selectedRange];
                    if index < selected.location { selected.location + selected.length } else { selected.location }
                } else {
                    index
                };
                self.setSelectedRange(NSRange::new(anchor.min(index), anchor.abs_diff(index)));
                return;
            }
        }
        if let Some(address) = link.downcast_ref::<NSString>() {
            self.open_note_link(&address.to_string());
        }
    }

    /// The inline link whose text the caret is in, from what the last pass
    /// read; `None` while the note has changed since.
    unsafe fn caret_link(&self) -> Option<(u64, std::sync::Arc<String>, LinkSource)> {
        let marked: bool = msg_send![self, hasMarkedText];
        if marked || self.ivars().raw.get() || !self.isEditable() || !editor_focused(self) {
            return None;
        }
        let selection: NSRange = msg_send![self, selectedRange];
        if selection.length != 0 {
            return None;
        }
        if self.ivars().selected_image.get().is_some()
            || !self.ivars().selected_blocks.borrow().1.is_empty()
            || self.ivars().links.borrow().2.is_empty()
        {
            return None;
        }
        let model = self.document_model();
        let links = self.ivars().links.borrow();
        let (mark, length, links) = &*links;
        if *length != model.source_len || *mark != model.fingerprint {
            return None;
        }
        let caret = model.offsets.byte_for_utf16(selection.location);
        let link = links.iter().find(|link| link.label.start <= caret && caret <= link.label.end)?.clone();
        Some((*mark, model.source.clone(), link))
    }

    unsafe fn link_box(&self) -> Option<Retained<LinkBox>> {
        self.subviews().into_iter().find_map(|view| view.downcast::<LinkBox>().ok())
    }

    /// Show the box under the link the caret is in and put it away
    /// everywhere else. While its address is being edited it stays.
    unsafe fn follow_link(&self) {
        let existing = self.link_box();
        if existing.as_ref().is_some_and(|link_box| link_box.editing()) {
            return;
        }
        let Some((mark, source, link)) = self.caret_link() else {
            if let Some(link_box) = existing.filter(|link_box| !link_box.isHidden()) {
                link_box.put_away();
            }
            return;
        };
        let Some(window) = self.window() else { return };
        // Anchor to the line being edited, including wrapped labels.
        let caret: NSRange = msg_send![self, selectedRange];
        let screen: NSRect = msg_send![self, firstRectForCharacterRange: caret, actualRange: std::ptr::null_mut::<NSRange>()];
        if screen.size.height <= 0.0 {
            return;
        }
        let line = self.convertRect_fromView(window.convertRectFromScreen(screen), None);
        let visible = self.visibleRect();
        let frame = link_box_frame(visible, line);
        let link_box = existing.unwrap_or_else(|| LinkBox::new(self));
        link_box.show(mark, &source, link, frame);
        // Tables and pictures are put back on every pass: the box goes on top.
        self.addSubview(&link_box);
    }

    /// ⌘K with the caret in a link: the address is selected for typing over.
    unsafe fn edit_caret_link(&self) -> bool {
        self.follow_link();
        let Some(link_box) = self.link_box().filter(|link_box| !link_box.isHidden()) else { return false };
        link_box.ivars().field.selectText(None);
        true
    }
}

#[cfg(test)]
#[test]
fn addresses_are_completed_or_refused() {
    for (typed, address) in [
        ("https://example.com/a", Some("https://example.com/a")),
        ("  HTTP://Example.com ", Some("HTTP://Example.com")),
        ("mailto:a@example.com", Some("mailto:a@example.com")),
        ("example.com", Some("https://example.com")),
        ("www.example.co.kr/강의?주=3", Some("https://www.example.co.kr/강의?주=3")),
        ("한글.kr", Some("https://한글.kr")),
        ("example.com:8080/x", Some("https://example.com:8080/x")),
        ("ko.wikipedia.org/wiki/세포_(생물학)", Some("https://ko.wikipedia.org/wiki/세포_%28생물학%29")),
        ("https://example.com/a b", Some("https://example.com/a%20b")),
        ("name@example.com", Some("mailto:name@example.com")),
        // Neither an address nor a domain.
        ("", None),
        ("https://", None),
        ("그냥 글", None),
        ("example", None),
        ("노트.md", None),
        ("report.pdf", None),
        ("a..b", None),
        ("-a.com", None),
        ("example.c", None),
        ("two words.com", None),
    ] {
        assert_eq!(link_address(typed).as_deref(), address, "{typed:?}");
    }
}

#[cfg(test)]
#[test]
fn only_written_web_and_mail_addresses_open() {
    for (address, opened) in [
        ("https://example.com/a", true),
        ("HTTP://example.com", true),
        // AI 답변과 달리 노트의 `열기`는 메일 주소도 연다.
        ("mailto:a@example.com", true),
        ("MAILTO:a@example.com", true),
        ("mailto:", false),
        ("example.com", false),
        ("script.py", false),
        ("paper.tex", false),
        ("v1.2.md", false),
        ("file:///tmp/example.md", false),
        ("javascript:alert(1)", false),
        ("data:text/html,example", false),
        ("lecture.mp4", false),
        ("../notes/week1.md", false),
        ("https://", false),
        ("", false),
    ] {
        assert_eq!(opens(address), opened, "{address:?}");
    }
}

#[cfg(test)]
#[test]
fn note_urls_keep_unicode_paths_and_skip_code_images_and_existing_links() {
    let source = "😀 (https://example.org/한국어_(문서)). [https://label.example](https://dest.example)\n\n\
        `https://code.example` ![https://alt.example](image.png)\n\n\
        ```\nhttps://fenced.example\n```\n\nhttp://localhost:3000/a_b?x=1&y=2.";
    let links: Vec<_> = spans(source).into_iter().filter_map(|span| {
        let Treatment::Link(url) = span.treatment else { return None };
        Some((&source[span.bytes], url))
    }).collect();
    assert_eq!(links, [
        ("https://example.org/한국어_(문서)", "https://example.org/한국어_(문서)".to_owned()),
        ("[https://label.example](https://dest.example)", "https://dest.example".to_owned()),
        ("http://localhost:3000/a_b?x=1&y=2", "http://localhost:3000/a_b?x=1&y=2".to_owned()),
    ]);
}

#[cfg(test)]
#[test]
fn inline_links_give_their_label_and_address() {
    let source = "앞 [글 [안]](https://example.com/a \"제목\") 뒤 [둘](<a b.md>) [셋][ref] <https://auto.example>\n\n[ref]: https://example.com\n";
    let links = link_sources(source, &spans(source));
    let read: Vec<(&str, &str)> = links.iter().map(|link| (&source[link.label.clone()], &source[link.address.clone()])).collect();
    assert_eq!(read, [("글 [안]", "https://example.com/a"), ("둘", "<a b.md>")]);
    assert_eq!(&source[links[0].bytes.clone()], "[글 [안]](https://example.com/a \"제목\")");
    assert_eq!(LinkBox::shown(source, &links[1]), "a b.md");
}
