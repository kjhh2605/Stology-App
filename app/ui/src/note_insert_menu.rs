pub const DIAGRAM_SYMBOL: &str = "square.on.circle";

impl MarkdownEditor {
    unsafe fn note_insert_menu(&self) -> Option<Retained<NSMenu>> {
        if !self.isEditable() {
            return None;
        }
        commit_composition(self);
        let menu = NSMenu::new(self.mtm());
        menu.setAutoenablesItems(false);
        menu.setAllowsContextMenuPlugIns(false);
        let source = self.string().to_string();
        if !self.selected_blocks(&source, &note_structure(&source)).is_empty() {
            self.add_block_menu_items(&menu);
            menu_icons::inline(&menu);
            return Some(menu);
        }
        for (title, symbol, action) in [
            (
                "코드 블록",
                "chevron.left.forwardslash.chevron.right",
                sel!(insertNoteCode:),
            ),
            ("표", "tablecells", sel!(insertNoteTable:)),
            ("다이어그램", DIAGRAM_SYMBOL, sel!(createNoteDiagram:)),
        ] {
            if action == sel!(createNoteDiagram:) && self.ivars().create_diagram.get().is_none() {
                continue;
            }
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()),
                &NSString::from_str(title),
                Some(action),
                &NSString::new(),
            );
            item.setImage(menu_symbol(symbol).as_deref());
            item.setTarget(Some(self));
            menu.addItem(&item);
        }
        if let Some(active) = phone_photo_state() {
            menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
            let (title, symbol) = if active {
                ("휴대폰 촬영 끝내기", "iphone.slash")
            } else {
                ("휴대폰으로 사진 촬영", "iphone")
            };
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()),
                &NSString::from_str(title),
                Some(sel!(phonePhoto:)),
                &NSString::new(),
            );
            item.setImage(menu_symbol(symbol).as_deref());
            item.setTarget(Some(self));
            menu.addItem(&item);
        }
        menu_icons::inline(&menu);
        Some(menu)
    }

    /// Actions for the selected blocks, and asking the study assistant about them.
    unsafe fn add_block_menu_items(&self, menu: &NSMenu) {
        for (title, symbol, action, key, mine) in [
            ("잘라내기", "scissors", sel!(cut:), "", true),
            ("복사", "doc.on.doc", sel!(copy:), "", true),
            ("삭제", "trash", sel!(deleteSelectedBlocks:), "", true),
            ("학습도우미에게 묻기", "sparkles", sel!(askAssistant:), "l", false),
        ] {
            if !mine {
                menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
            }
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            );
            item.setImage(menu_symbol(symbol).as_deref());
            // The app delegate answers askAssistant: through the responder chain.
            if mine { item.setTarget(Some(self)); }
            menu.addItem(&item);
        }
    }

    unsafe fn insert_block_text(&self, replacement: &NSString, range: NSRange) {
        // This is a complete Markdown edit. Bypass smart typing and multi-selection replacement.
        let _own = OwnEdit::begin();
        let _: () = msg_send![super(self), insertText:replacement, replacementRange:range];
    }
}

thread_local! {
    static PHONE_PHOTO: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
    static PHONE_PHOTO_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// What the menu's phone photo item does. The item is there only when the
/// app has said so; it starts a session, or ends the one that is open.
pub fn set_phone_photo_action(action: Option<fn()>) {
    PHONE_PHOTO.with(|cell| cell.set(action));
}
pub fn set_phone_photo_active(active: bool) {
    PHONE_PHOTO_ACTIVE.with(|cell| cell.set(active));
}
/// `None` without the action; otherwise whether a session is open.
fn phone_photo_state() -> Option<bool> {
    PHONE_PHOTO.with(std::cell::Cell::get).map(|_| PHONE_PHOTO_ACTIVE.with(std::cell::Cell::get))
}
fn phone_photo_toggle() {
    if let Some(action) = PHONE_PHOTO.with(std::cell::Cell::get) {
        action();
    }
}

/// The line a picture that arrives on its own goes under, as a byte on that
/// line for `note_block_edit`. That is the line of the caret, or the end of
/// what the caret is inside: the row of a placed picture and its side
/// column, a code block, a table. Pictures already standing under that line
/// are passed, so that photos taken one after another stay in order.
fn picture_landing(
    source: &str,
    note: &[note_blocks::Block],
    images: &[image_edit::markdown::ImageLink],
    caret: usize,
) -> usize {
    use note_blocks::{Kind, Placement};
    let Some(mut at) = note_blocks::block_at(note, caret) else {
        return caret;
    };
    if note[at].kind == Kind::Blank {
        return caret;
    }
    let rows = note_blocks::rows(note, |index| {
        if note[index].kind != Kind::Image {
            return None;
        }
        let link = images.iter().find(|image| note[index].bytes.contains(&image.bytes.start))?;
        Some((image_edit::placement(link), link.beside))
    });
    if let Some(row) = rows.iter().find(|row| row.media == at || row.side.contains(&at)) {
        at = row.side.end.max(row.media + 1) - 1;
    }
    let whole_row = |index: usize| {
        rows.iter().any(|row| row.media == index && row.placement == Placement::Full)
    };
    loop {
        // A picture under a line of text has one blank line above it.
        let gap = note[at].kind != Kind::Image && note.get(at + 1).is_some_and(|b| b.kind == Kind::Blank);
        let next = at + 1 + usize::from(gap);
        if next < note.len() && whole_row(next) {
            at = next;
        } else {
            break;
        }
    }
    let block = note[at].bytes.clone();
    let end = block.start + source[block.clone()].trim_end().len();
    source[block.start..end].rfind('\n').map_or(block.start, |n| block.start + n + 1)
}

pub fn set_menu_diagram_action(text: &NSTextView, create: Option<fn()>) {
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        editor.ivars().create_diagram.set(create);
    }
}

fn note_block_edit(
    source: &str,
    caret: usize,
    block: &str,
    block_caret: usize,
) -> markdown_input::Edit {
    let line_start = source[..caret].rfind('\n').map_or(0, |i| i + 1);
    let line = source[line_start..]
        .split_inclusive('\n')
        .next()
        .unwrap_or("");
    let next = line_start + line.len();
    let blank = line.trim().is_empty();
    let mut start = if blank { line_start } else { next };
    let following = source[start..].split_inclusive('\n').next().unwrap_or("");
    let mut end = if following.trim().is_empty() {
        start + following.len()
    } else {
        start
    };
    let newline = if line.ends_with("\r\n") || (!line.ends_with('\n') && source.contains("\r\n")) {
        "\r\n"
    } else {
        "\n"
    };
    let mut replacement = String::new();
    if !blank && !line.ends_with('\n') {
        replacement.push_str(newline);
    }
    // Split an existing fenced block around a new sibling so the insertion is rendered.
    let enclosing = code_blocks(source).into_iter().find(|b| {
        b.open.end <= start
            && (start < b.close.start || (start == b.close.start && (b.close.is_empty() || !blank)))
            && (b.close.is_empty() || start < b.bytes.end)
    });
    let mut reopen = None;
    if let Some(b) = enclosing {
        if start == b.open.end {
            start = b.open.start;
        } else {
            replacement.push_str(&b.fence);
            replacement.push_str(newline);
        }
        if end < b.close.start {
            reopen = Some(&source[b.open]);
        } else if !b.close.is_empty() {
            // The last code line already has a closing fence. Move it ahead of the new block.
            end = b.close.start
                + source[b.close.start..]
                    .split_inclusive('\n')
                    .next()
                    .unwrap()
                    .len();
        }
    }
    // A table is one only under a blank line; under a quote or a list item
    // it would be read as more of their text. `table_shortcut` writes it so too.
    // So does a picture: in the same paragraph it would be an image inside a sentence.
    if block.starts_with('|') || block.starts_with("![") {
        let above = &source[..start];
        let blank_above = above.strip_suffix('\n').is_none_or(|head| head.rsplit('\n').next().unwrap_or("").trim().is_empty());
        if !replacement.is_empty() || !blank_above {
            replacement.push_str(newline);
        }
    }
    let caret = start + replacement.len() + block[..block_caret].replace('\n', newline).len();
    replacement.push_str(&block.replace('\n', newline));
    if let Some(opener) = reopen {
        replacement.push_str(opener);
    }
    markdown_input::Edit {
        range: start..end,
        replacement,
        caret,
    }
}

unsafe fn insert_note_block(
    text: &NSTextView,
    selection: NSRange,
    block: &str,
    block_caret: usize,
) {
    let Some(editor) = text.downcast_ref::<MarkdownEditor>() else {
        return;
    };
    let marked: bool = msg_send![text, hasMarkedText];
    if marked || !text.isEditable() {
        return;
    }
    let source = text.string().to_string();
    let edit = note_block_edit(
        &source,
        byte_for_utf16(&source, selection.location),
        block,
        block_caret,
    );
    let range = utf16_range(&source, edit.range.clone());
    let offset = edit.caret - edit.range.start;
    let caret = NSRange::new(
        range.location + edit.replacement[..offset].encode_utf16().count(),
        0,
    );
    if let Some(window) = text.window() {
        window.makeFirstResponder(Some(text));
    }
    text.breakUndoCoalescing();
    editor.insert_block_text(&NSString::from_str(&edit.replacement), range);
    text.setSelectedRange(caret);
    text.scrollRangeToVisible(caret);
    text.breakUndoCoalescing();
}

#[cfg(test)]
mod note_insert_tests {
    use super::*;

    fn insert(source: &str, block: &str, caret_in_block: usize) -> (String, usize) {
        let at = source.find('¦').unwrap();
        let mut source = source.replace('¦', "");
        let edit = note_block_edit(&source, at, block, caret_in_block);
        source.replace_range(edit.range, &edit.replacement);
        (source, edit.caret)
    }

    #[test]
    fn inserts_at_blank_line_or_immediately_below_whole_text_line() {
        for (source, expected) in [
            ("¦", "BLOCK\n"),
            ("앞\n \t¦ \n뒤", "앞\nBLOCK\n뒤"),
            ("한¦😀글\n뒤", "한😀글\nBLOCK\n뒤"),
            ("¦문장\n  \n뒤", "문장\nBLOCK\n뒤"),
            ("마지¦막", "마지막\nBLOCK\n"),
            ("마지막\n¦", "마지막\nBLOCK\n"),
            ("앞\r\n\t¦\r\n뒤", "앞\r\nBLOCK\r\n뒤"),
        ] {
            let (actual, caret) = insert(source, "BLOCK\n", 1);
            assert_eq!(actual, expected);
            assert_eq!(&actual[caret..caret + 4], "LOCK");
        }
    }

    #[test]
    fn menu_blocks_render_between_existing_paragraphs() {
        for input in ["앞¦ 문장\n뒤 문장", "앞 문장\n¦\n뒤 문장"] {
            let (table, caret) = insert(input, EMPTY_NOTE_TABLE, EMPTY_NOTE_TABLE.len());
            assert_eq!(table_previews(&table)[0].rows.len(), 2);
            assert_eq!(&table[caret..], "뒤 문장");
            let (code, caret) = insert(input, "```text\n\n```\n", 8);
            assert_eq!(code_blocks(&code)[0].open.end, caret);
            assert!(code[caret..].starts_with("\n```\n뒤 문장"));
        }
    }

    /// The table of the menu is a table wherever the caret was: under a
    /// quote or a list item it needs the blank line it gets, and after
    /// Enter in a quote that line is there already.
    #[test]
    fn a_table_from_the_menu_has_a_blank_line_above_it() {
        for (input, expected) in [
            ("> q¦", "> q\n\n"),
            ("> q\n¦", "> q\n\n"),
            ("> q\n\n¦\n", "> q\n\n"),
            ("> q\n\n¦\n뒤", "> q\n\n"),
            ("- q¦", "- q\n\n"),
            ("1. q\n¦", "1. q\n\n"),
            ("앞¦\n뒤", "앞\n\n"),
            ("앞\r\n¦", "앞\r\n\r\n"),
            ("¦", ""),
            ("앞\n\n¦", "앞\n\n"),
        ] {
            let (source, _) = insert(input, EMPTY_NOTE_TABLE, EMPTY_NOTE_TABLE.len());
            assert_eq!(table_previews(&source).len(), 1, "{input:?} gave {source:?}");
            let table = table_previews(&source).remove(0).bytes.start;
            assert_eq!(&source[..table], expected, "{input:?}");
        }
        // Code needs none.
        assert_eq!(insert("> q¦", "```text\n\n```\n", 8).0, "> q\n```text\n\n```\n");
    }

    const PHOTO: &str = "![이미지](<.images/new.jpg> \"stology:width=280;x=0.000;wrap=0\")\n\n";

    /// What a photo from the phone does to the note, and the line it went under.
    fn photo(input: &str) -> String {
        let caret = input.find('¦').unwrap();
        let mut source = input.replace('¦', "");
        let images = image_edit::markdown::images(&source);
        let under = picture_landing(&source, &note_structure(&source), &images, caret);
        let edit = note_block_edit(&source, under, PHOTO, PHOTO.len());
        source.replace_range(edit.range, &edit.replacement);
        source.replace(PHOTO.trim_end(), "NEW")
    }

    #[test]
    fn a_phone_photo_goes_on_the_line_under_the_one_being_written() {
        let old = |name: &str, layout: &str| format!("![이미지](<.images/{name}.jpg> \"stology:width=280;{layout}\")");
        let full = old("a", "x=0.000;wrap=0");
        let full_b = old("b", "x=0.000;wrap=0");
        let left = old("c", "x=0.000;wrap=1;beside=2");
        for (input, expected) in [
            // Under the caret's line, whatever part of the line the caret is in.
            ("쓰는 ¦중".to_owned(), "쓰는 중\n\nNEW\n\n".to_owned()),
            ("앞\n쓰는 ¦중\n뒤".to_owned(), "앞\n쓰는 중\n\nNEW\n\n뒤".to_owned()),
            ("- 항목¦\n- 다음".to_owned(), "- 항목\n\nNEW\n\n- 다음".to_owned()),
            // An empty line is the picture's own line.
            ("앞\n¦".to_owned(), "앞\n\nNEW\n\n".to_owned()),
            ("앞\n\n¦\n뒤".to_owned(), "앞\n\nNEW\n\n뒤".to_owned()),
            ("¦".to_owned(), "NEW\n\n".to_owned()),
            // The next photo goes under the one before it.
            (format!("쓰는 ¦중\n\n{full}\n\n뒤"), format!("쓰는 중\n\n{full}\n\nNEW\n\n뒤")),
            (format!("쓰는 ¦중\n\n{full}\n\n{full_b}\n\n"), format!("쓰는 중\n\n{full}\n\n{full_b}\n\nNEW\n\n")),
            (format!("{full}\n\n¦"), format!("{full}\n\nNEW\n\n")),
            // Never into the column beside a placed picture, or between its lines.
            (format!("{left}\n\n옆 ¦하나\n옆 둘\n아래"), format!("{left}\n\n옆 하나\n옆 둘\n\nNEW\n\n아래")),
            (format!("쓰는 ¦중\n\n{left}\n\n옆 하나\n옆 둘\n"), format!("쓰는 중\n\nNEW\n\n{left}\n\n옆 하나\n옆 둘\n")),
            // Under a code block, not inside it.
            ("```rust\none¦();\ntwo();\n```\n뒤".to_owned(), "```rust\none();\ntwo();\n```\n\nNEW\n\n뒤".to_owned()),
        ] {
            assert_eq!(photo(&input), expected, "{input:?}");
        }
    }

    #[test]
    fn inserting_after_the_last_code_line_does_not_leave_an_empty_panel() {
        let (source, _) = insert(
            "```rust\none¦();\n```\nafter",
            EMPTY_NOTE_TABLE,
            EMPTY_NOTE_TABLE.len(),
        );
        assert_eq!(code_blocks(&source).len(), 1);
        assert_eq!(
            source,
            format!("```rust\none();\n```\n\n{EMPTY_NOTE_TABLE}after")
        );
    }

    #[test]
    fn table_inserted_while_writing_code_is_a_rendered_sibling() {
        let (source, _) = insert(
            "```rust\none¦();\ntwo();\n```",
            EMPTY_NOTE_TABLE,
            EMPTY_NOTE_TABLE.len(),
        );
        assert_eq!(table_previews(&source).len(), 1);
        assert_eq!(code_blocks(&source).len(), 2);
        assert!(source.contains("```rust\ntwo();"));
    }
}
