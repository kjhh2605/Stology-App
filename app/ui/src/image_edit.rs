//! Clipboard attachments and native image controls; all document edits use NSTextView undo.
use super::*;
use objc2_foundation::{NSData, NSInsetRect};
use std::cell::Cell;
#[path = "../../shared/image_markdown.rs"]
#[allow(dead_code)]
pub mod markdown;

type DiagramOpener = fn(&str);
pub fn set_diagram_opener(open: DiagramOpener) { DIAGRAM_OPEN.with(|v|v.set(Some(open))); }
type Importer = fn(&[u8], &str) -> Result<(String, PathBuf), String>;
thread_local! {
    static DIAGRAM_OPEN: Cell<Option<DiagramOpener>> = const {Cell::new(None)};
    static IMPORTER: Cell<Option<Importer>> = const { Cell::new(None) };
    static IMAGE_CACHE: RefCell<Vec<(PathBuf, u64, Option<std::time::SystemTime>, Retained<NSImage>)>> = const { RefCell::new(Vec::new()) };
    static INTERACTING: Cell<bool> = const { Cell::new(false) };
}
pub fn set_image_importer(importer: Importer) {
    IMPORTER.with(|v| v.set(Some(importer)));
}
pub fn interacting() -> bool {
    INTERACTING.with(Cell::get)
}

const RESIZE_CORNER_SIZE: f64 = 48.0;
const RESIZE_EDGE_SIZE: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResizeHandle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Bottom,
    Top,
    Left,
    Right,
}
impl ResizeHandle {
    const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
        Self::Bottom,
        Self::Top,
        Self::Left,
        Self::Right,
    ];
    fn left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft | Self::Left)
    }
    fn top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight | Self::Top)
    }
    fn position(self) -> NSCursorFrameResizePosition {
        match self {
            Self::TopLeft => NSCursorFrameResizePosition::TopLeft,
            Self::TopRight => NSCursorFrameResizePosition::TopRight,
            Self::BottomLeft => NSCursorFrameResizePosition::BottomLeft,
            Self::BottomRight => NSCursorFrameResizePosition::BottomRight,
            Self::Bottom => NSCursorFrameResizePosition::Bottom,
            Self::Top => NSCursorFrameResizePosition::Top,
            Self::Left => NSCursorFrameResizePosition::Left,
            Self::Right => NSCursorFrameResizePosition::Right,
        }
    }
    fn rect(self, size: NSSize) -> NSRect {
        // Leave a move target in the middle even for very small images.
        let w = RESIZE_CORNER_SIZE.min(size.width / 3.0);
        let h = RESIZE_CORNER_SIZE.min(size.height / 3.0);
        if matches!(self, Self::Top | Self::Bottom) {
            let edge = RESIZE_EDGE_SIZE.min(size.height / 3.0);
            NSRect::new(
                NSPoint::new(w, if self.top() { 0.0 } else { size.height - edge }),
                NSSize::new(size.width - 2.0 * w, edge),
            )
        } else if matches!(self, Self::Left | Self::Right) {
            let edge = RESIZE_EDGE_SIZE.min(size.width / 3.0);
            NSRect::new(
                NSPoint::new(if self.left() { 0.0 } else { size.width - edge }, h),
                NSSize::new(edge, size.height - 2.0 * h),
            )
        } else {
            NSRect::new(
                NSPoint::new(
                    if self.left() { 0.0 } else { size.width - w },
                    if self.top() { 0.0 } else { size.height - h },
                ),
                NSSize::new(w, h),
            )
        }
    }
}
fn resize_handle(point: NSPoint, size: NSSize) -> Option<ResizeHandle> {
    ResizeHandle::ALL.into_iter().find(|handle| {
        let r = handle.rect(size);
        point.x >= r.origin.x
            && point.x <= r.origin.x + r.size.width
            && point.y >= r.origin.y
            && point.y <= r.origin.y + r.size.height
    })
}
fn resized_frame(
    original: NSRect,
    handle: ResizeHandle,
    dx: f64,
    dy: f64,
    max_width: f64,
) -> NSRect {
    let ratio = original.size.height / original.size.width;
    let change = if matches!(handle, ResizeHandle::Top | ResizeHandle::Bottom) {
        (if handle.top() { -dy } else { dy }) / ratio
    } else if matches!(handle, ResizeHandle::Left | ResizeHandle::Right) {
        if handle.left() { -dx } else { dx }
    } else {
        // Project pointer motion onto the image's aspect ratio: vertical drags work too.
        ((if handle.left() { -dx } else { dx }) + (if handle.top() { -dy } else { dy }) * ratio)
            / (1.0 + ratio * ratio)
    };
    let limit = if handle.left() {
        original.origin.x + original.size.width - EDITOR_INSET
    } else {
        max_width - (original.origin.x - EDITOR_INSET)
    };
    let width = (original.size.width + change).clamp(32.0, limit.max(32.0));
    NSRect::new(
        NSPoint::new(
            if handle.left() {
                original.origin.x + original.size.width - width
            } else {
                original.origin.x
            },
            original.origin.y,
        ),
        NSSize::new(width, width * ratio),
    )
}

#[allow(deprecated)]
unsafe fn resize_cursor(handle: ResizeHandle) -> Retained<NSCursor> {
    let available: bool = msg_send![NSCursor::class(),respondsToSelector:sel!(frameResizeCursorFromPosition:inDirections:)];
    if available {
        NSCursor::frameResizeCursorFromPosition_inDirections(
            handle.position(),
            NSCursorFrameResizeDirections::All,
        )
    } else {
        // Public AppKit fallback for macOS 14, which predates frame resize cursors.
        if matches!(handle, ResizeHandle::Top | ResizeHandle::Bottom) {
            return NSCursor::resizeUpDownCursor();
        }
        if matches!(handle, ResizeHandle::Left | ResizeHandle::Right) {
            return NSCursor::resizeLeftRightCursor();
        }
        let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(24.0, 24.0));
        image.lockFocus();
        let path = NSBezierPath::bezierPath();
        for (a, b) in [
            ((5., 19.), (19., 5.)),
            ((5., 12.), (5., 19.)),
            ((5., 19.), (12., 19.)),
            ((12., 5.), (19., 5.)),
            ((19., 5.), (19., 12.)),
        ] {
            let flip = matches!(handle, ResizeHandle::TopRight | ResizeHandle::BottomLeft);
            path.moveToPoint(NSPoint::new(a.0, if flip { 24.0 - a.1 } else { a.1 }));
            path.lineToPoint(NSPoint::new(b.0, if flip { 24.0 - b.1 } else { b.1 }));
        }
        NSColor::whiteColor().setStroke();
        path.setLineWidth(4.0);
        path.stroke();
        NSColor::blackColor().setStroke();
        path.setLineWidth(2.0);
        path.stroke();
        image.unlockFocus();
        NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &image, NSPoint::new(12.0, 12.0))
    }
}

pub unsafe fn load_image(path: &Path, metadata: &std::fs::Metadata) -> Option<Retained<NSImage>> {
    IMAGE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let modified = metadata.modified().ok();
        // The picture used last goes to the back and the least used one is
        // dropped first: a note with more pictures than the cache holds
        // would otherwise miss on every one of them, on every pass.
        if let Some(index) = cache
            .iter()
            .position(|(p, size, time, _)| p == path && *size == metadata.len() && *time == modified)
        {
            let entry = cache.remove(index);
            let image = entry.3.clone();
            cache.push(entry);
            return Some(image);
        }
        cache.retain(|(p, _, _, _)| p != path);
        let owned = path.parent().and_then(Path::file_name).is_some_and(|name|name==".diagram")
            && path.file_name().and_then(|n|n.to_str()).is_some_and(markdown::diagram_filename);
        let image = if owned && metadata.len() <= stology_core::diagram_svg::LIMIT as u64 {
            std::fs::read_to_string(path).ok()
                .and_then(|svg| stology_core::diagram_svg::Diagram::read(&svg).ok())
                .map(|(diagram, title)| {
                    let image = diagram_paint::image(diagram);
                    image.setAccessibilityDescription(Some(&NSString::from_str(&title)));
                    image
                })
        } else {None}.or_else(|| NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path.to_str()?)))?;
        if cache.len() >= 256 {
            cache.remove(0);
        }
        cache.push((path.to_owned(), metadata.len(), modified, image.clone()));
        Some(image)
    })
}

pub unsafe fn has_clipboard_image() -> bool {
    let board = NSPasteboard::generalPasteboard();
    let types = objc2_foundation::NSArray::from_slice(&[
        NSPasteboardTypePNG,
        &NSString::from_str("public.jpeg"),
        NSPasteboardTypeTIFF,
        &NSString::from_str("public.file-url"),
    ]);
    board.availableTypeFromArray(&types).is_some()
}

pub unsafe fn paste(text: &NSTextView) -> bool {
    if !text.isEditable() {
        return false;
    }
    let marked: bool = msg_send![text, hasMarkedText];
    if marked {
        return false;
    }
    let board = NSPasteboard::generalPasteboard();
    // Prefer the actual copied file over Finder's icon representation.
    let file_url_type = NSString::from_str("public.file-url");
    let mut encoded: Option<(Vec<u8>, &str)> = None;
    if let Some(url) = board
        .stringForType(&file_url_type)
        .and_then(|s| NSURL::URLWithString(&s))
    {
        encoded = file_path(&url).and_then(|path| picture_file(&path));
        if encoded.is_none() {
            return false;
        }
    }
    if encoded.is_none() {
        if let Some(data) = board.dataForType(NSPasteboardTypePNG) {
            encoded = Some((data.to_vec(), "png"));
        } else if let Some(data) = board.dataForType(&NSString::from_str("public.jpeg")) {
            encoded = Some((data.to_vec(), "jpg"));
        } else if let Some(data) = board.dataForType(NSPasteboardTypeTIFF) {
            if data.length() > 80 * 1024 * 1024 {
                show_error("이미지가 너무 큽니다");
                return true;
            }
            if let Some(bitmap) = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data) {
                if bitmap.pixelsWide().saturating_mul(bitmap.pixelsHigh()) > 40_000_000 {
                    show_error("이미지는 4천만 픽셀 이하로 붙여넣어 주세요");
                    return true;
                }
                if let Some(png) = bitmap.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                ) {
                    encoded = Some((png.to_vec(), "png"));
                }
            }
        }
    }
    let Some((bytes, extension)) = encoded else {
        return false;
    };
    let range: NSRange = msg_send![text, selectedRange];
    import_picture(text, range, &bytes, extension, &|message| unsafe { show_error(message) });
    true
}

/// The file a pasteboard URL names.
unsafe fn file_path(url: &NSURL) -> Option<PathBuf> {
    if !url.isFileURL() {
        return None;
    }
    Some(PathBuf::from(url.path()?.to_string()))
}

/// A PNG or JPEG file of a size a note takes, as its bytes and extension.
fn picture_file(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 20 * 1024 * 1024) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some((bytes, "png"))
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some((bytes, "jpg"))
    } else {
        None
    }
}

/// The files a drag names that are pictures by their names. Nothing is read
/// while the pointer is still moving.
pub unsafe fn picture_paths(board: &NSPasteboard) -> Vec<PathBuf> {
    let file_url_type = NSString::from_str("public.file-url");
    let Some(items) = board.pasteboardItems() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.stringForType(&file_url_type))
        .filter_map(|url| NSURL::URLWithString(&url))
        .filter_map(|url| file_path(&url))
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| ["png", "jpg", "jpeg"].contains(&extension.to_ascii_lowercase().as_str()))
        })
        .collect()
}

/// Picture files dropped on the note at character `index`. Each becomes a
/// block of its own after the block it was dropped on, as one undo step each.
/// Why one is not taken goes to the status line: an alert here would hold up
/// the drag in the app it came from.
pub unsafe fn drop_pictures(text: &NSTextView, board: &NSPasteboard, index: usize) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    if !text.isEditable() || marked {
        return false;
    }
    let say = |message: &str| super::notice(&format!("이미지를 넣지 못했습니다 · {message}"));
    let files: Vec<_> = picture_paths(board).iter().filter_map(|path| picture_file(path)).collect();
    if files.is_empty() {
        say("PNG·JPEG 그림 파일(20 MiB 이하)만 넣을 수 있습니다");
        return false;
    }
    let source = text.string().to_string();
    let at = byte_for_utf16(&source, index.min(text.string().length()));
    let end = note_structure(&source)
        .into_iter()
        .find(|block| block.bytes.start <= at && at < block.bytes.end)
        .map_or_else(|| source[at..].find('\n').map_or(source.len(), |n| at + n), |block| block.bytes.end);
    let at = source[..end].trim_end_matches(['\r', '\n']).len();
    let mut range = NSRange::new(utf16_offset(&source, at), 0);
    for (bytes, extension) in &files {
        if !import_picture(text, range, bytes, extension, &say) {
            break;
        }
        range = msg_send![text, selectedRange];
    }
    if let Some(window) = text.window() {
        window.makeFirstResponder(Some(text));
    }
    true
}

/// Keep one encoded picture with the note's attachments. Says why when it
/// cannot: the link to write and the folder the link is relative to.
unsafe fn store_picture(bytes: &[u8], extension: &str) -> Result<(String, PathBuf), String> {
    if bytes.len() > 20 * 1024 * 1024 {
        return Err("이미지는 20 MiB 이하만 넣을 수 있습니다".into());
    }
    let data = NSData::with_bytes(bytes);
    let Some(bitmap) = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data) else {
        return Err("이미지를 읽을 수 없습니다".into());
    };
    if bitmap.pixelsWide() <= 0
        || bitmap.pixelsHigh() <= 0
        || bitmap.pixelsWide().saturating_mul(bitmap.pixelsHigh()) > 40_000_000
    {
        return Err("이미지 크기가 지원 범위를 벗어났습니다".into());
    }
    IMPORTER.with(|v| {
        v.get()
            .ok_or_else(|| "이미지 저장소가 연결되지 않았습니다".to_owned())
            .and_then(|f| f(bytes, extension))
    })
}

/// Put one encoded picture into the note's storage and its Markdown at
/// `range`. Says why when it cannot.
unsafe fn import_picture(text: &NSTextView, range: NSRange, bytes: &[u8], extension: &str, say: &dyn Fn(&str)) -> bool {
    match store_picture(bytes, extension) {
        Ok((destination, base)) => {
            insert_attachment(text,range,"이미지",&destination,&base,280.);
            true
        }
        Err(message) => {
            say(&message);
            false
        }
    }
}

/// The bytes as the note keeps pictures: PNG and JPEG as they are, anything
/// else AppKit reads (a phone's HEIC) as JPEG.
unsafe fn kept_format(bytes: &[u8]) -> Option<(std::borrow::Cow<'_, [u8]>, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((bytes.into(), "png"));
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some((bytes.into(), "jpg"));
    }
    let bitmap = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &NSData::with_bytes(bytes))?;
    let key: &NSString = NSImageCompressionFactor;
    let quality = objc2_foundation::NSNumber::new_f64(0.9);
    let properties = NSDictionary::from_slices(&[key], &[&*quality as &AnyObject]);
    let jpeg = bitmap.representationUsingType_properties(NSBitmapImageFileType::JPEG, &properties)?;
    Some((jpeg.to_vec().into(), "jpg"))
}

/// A picture that arrives on its own while the note is being written: a
/// photo sent from the phone. It goes on the line under the one the caret is
/// on, and the caret stays in its sentence. On an empty line the picture
/// takes that line and the caret goes under it. `None` while it has to wait:
/// a syllable is being composed, or a picture is being dragged.
pub unsafe fn insert_below(text: &NSTextView, bytes: &[u8]) -> Option<Result<(), String>> {
    let marked: bool = msg_send![text, hasMarkedText];
    if marked || interacting() {
        return None;
    }
    if !text.isEditable() {
        return Some(Err("이 노트는 지금 고칠 수 없습니다".into()));
    }
    let Some((bytes, extension)) = kept_format(bytes) else {
        return Some(Err("이미지를 읽을 수 없습니다".into()));
    };
    let (destination, base) = match store_picture(&bytes, extension) {
        Ok(stored) => stored,
        Err(message) => return Some(Err(message)),
    };
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        *editor.ivars().base_directory.borrow_mut() = Some(base.clone());
    }
    let source = text.string().to_string();
    let selection: NSRange = msg_send![text, selectedRange];
    let caret = byte_for_utf16(&source, (selection.location + selection.length).min(text.string().length()));
    let line = source[..caret].rfind('\n').map_or(0, |n| n + 1)..source[caret..].find('\n').map_or(source.len(), |n| caret + n);
    let on_empty_line = source[line].trim().is_empty();
    let under = picture_landing(&source, &note_structure(&source), &images_cached(&source), caret);
    let markup = attachment_markup("이미지", &destination, 280.);
    let edit = note_block_edit(&source, under, &markup, markup.len());
    let range = utf16_range(&source, edit.range.clone());
    let after = range.location + edit.replacement[..edit.caret - edit.range.start].encode_utf16().count();
    text.breakUndoCoalescing();
    super::own_insert(text, &edit.replacement, range);
    text.setSelectedRange(if on_empty_line { NSRange::new(after, 0) } else { selection });
    text.breakUndoCoalescing();
    style_with_base(text, Some(&base));
    Some(Ok(()))
}
pub(super) fn is_diagram_link(destination: &str) -> bool {
    destination.trim_start_matches("../").strip_prefix(".diagram/").is_some_and(markdown::diagram_filename)
}

/// New attachments take a whole row; `wrap=1` opens the column beside them.
pub(super) fn attachment_markup(alt: &str, destination: &str, width: f64) -> String {
    format!("![{alt}](<{destination}> \"stology:width={width:.0};x=0.000;wrap=0\")\n\n")
}

/// Older notes stored a free horizontal position. It now only picks a side.
pub(super) fn placement(link: &markdown::ImageLink) -> Placement {
    if !link.wrap {
        Placement::Full
    } else if link.x < 0.5 {
        Placement::Left
    } else {
        Placement::Right
    }
}

pub(super) fn placed(link: &markdown::ImageLink, width: f64, placement: Placement) -> String {
    let x = if placement == Placement::Right { 1.0 } else { 0.0 };
    link.markdown_at(&link.destination, width, x, placement != Placement::Full, 0.0)
}

pub(super) unsafe fn insert_attachment(text:&NSTextView, range:NSRange, alt:&str, destination:&str, base:&Path, width:f64) {
    if let Some(editor)=text.downcast_ref::<MarkdownEditor>() {
        *editor.ivars().base_directory.borrow_mut()=Some(base.to_owned());
    }
    let source=text.string().to_string();
    let start=byte_for_utf16(&source,range.location);
    let prefix=if start>0 && !source[..start].ends_with('\n'){"\n\n"}else{""};
    let markup = format!("{prefix}{}", attachment_markup(alt, destination, width));
    text.breakUndoCoalescing();
    super::own_insert(text, &markup, range);
    text.breakUndoCoalescing();
    style_with_base(text,Some(base));
}

unsafe fn show_error(message: &str) {
    let alert = NSAlert::new(MainThreadMarker::new().unwrap());
    alert.setMessageText(&NSString::from_str("이미지를 넣지 못했습니다"));
    alert.setInformativeText(&NSString::from_str(message));
    alert.runModal();
}

// A layout pass recreates InlineImage views. Anchor selection to this occurrence
// in the editor so a refresh or a second link to the same SVG cannot move it.
pub(super) fn select_image(text: &NSTextView, anchor: Option<usize>) {
    let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return };
    if editor.ivars().selected_image.replace(anchor) != anchor {
        for child in editor.subviews() {
            if let Some(image) = child.downcast_ref::<InlineImage>() {
                image.sync_selection();
            }
        }
    }
}

fn selected_view(text: &MarkdownEditor) -> Option<Retained<InlineImage>> {
    let anchor = text.ivars().selected_image.get()?;
    text.subviews()
        .into_iter()
        .filter_map(|child| child.downcast::<InlineImage>().ok())
        .find(|image| image.ivars().link.borrow().bytes.start == anchor)
}

pub(super) fn selected_picture(text: &MarkdownEditor) -> Option<Retained<InlineImage>> {
    selected_view(text).filter(|image| image.diagram_link().is_none())
}

pub(super) unsafe fn copy_picture(image: &InlineImage) {
    // Copy the attachment itself so another note can import it under its own base.
    let link = image.ivars().link.borrow();
    let base = image.ivars().base.borrow();
    let path = base.as_deref().unwrap_or(Path::new("")).join(&link.destination);
    let Some((bytes, extension)) = picture_file(&path) else {
        NSBeep();
        return;
    };
    let jpeg = NSString::from_str("public.jpeg");
    let kind = if extension == "png" { NSPasteboardTypePNG } else { &jpeg };
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    if !board.setData_forType(Some(&NSData::with_bytes(&bytes)), kind) {
        NSBeep();
    }
}

pub(super) unsafe fn delete_selected_image(text: &MarkdownEditor) -> bool {
    let Some(image) = selected_view(text) else { return false };
    let marked: bool = msg_send![text, hasMarkedText];
    if !text.isEditable() || marked { return false; }
    image.replace("");
    true
}

// The editable view grows temporarily. Markdown and TextKit always use the
// content frame, so selecting an attachment never changes its line wrapping.
const SELECTION_MARGIN:f64=11.;
fn draw_resize_handles(size: NSSize) {
    let side = 7.0_f64.min(size.width / 4.).min(size.height / 4.);
    if side < 1. { return; }
    let inset = side / 2. + 0.5;
    let left = inset;
    let right = size.width - inset;
    let top = inset;
    let bottom = size.height - inset;
    let center_x = size.width / 2.;
    let center_y = size.height / 2.;
    let accent = crate::theme::accent();
    accent.setStroke();
    let outline = NSBezierPath::bezierPathWithRect(NSRect::new(
        NSPoint::new(left, top), NSSize::new(right-left, bottom-top)));
    outline.setLineWidth(1.25);
    outline.stroke();
    NSColor::whiteColor().setFill();
    for (x,y) in [(left,top),(center_x,top),(right,top),(right,center_y),
                  (right,bottom),(center_x,bottom),(left,bottom),(left,center_y)] {
        let handle=NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
            NSRect::new(NSPoint::new(x-side/2., y-side/2.),NSSize::new(side,side)),1.5,1.5);
        handle.fill();
        handle.setLineWidth(1.25);
        handle.stroke();
    }
}

/// A place an attachment can be dropped: in front of block `index`.
#[derive(Clone, Copy)]
pub(super) struct DropAnchor {
    index: usize,
    top: f64,
}

// Attachments move between whole blocks. An image written inside a sentence
// stays where its Markdown puts it.
unsafe fn drop_anchors(text: &NSTextView, link: &markdown::ImageLink) -> (usize, Vec<DropAnchor>) {
    let source = text.string().to_string();
    if !source.is_char_boundary(link.bytes.end) || !standalone(&source, &link.bytes) { return (usize::MAX, Vec::new()); }
    let note = note_structure(&source);
    let own = note_blocks::block_at(&note, link.bytes.start).unwrap_or(usize::MAX);
    let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return (usize::MAX, Vec::new()) };
    let boxes = editor.block_boxes(&source, &note);
    let mut anchors: Vec<_> = boxes.iter().enumerate()
        .filter_map(|(index, outline)| outline.map(|b| DropAnchor { index, top: b.rect.origin.y }))
        .collect();
    let end = boxes.iter().flatten().map(|b| b.rect.origin.y + b.rect.size.height).fold(0.0, f64::max);
    anchors.push(DropAnchor { index: note.len(), top: end });
    (own, anchors)
}

pub(super) struct ImageState {
    pub selected: Cell<bool>,
    pub text: Weak<NSTextView>,
    pub link: RefCell<markdown::ImageLink>,
    pub fingerprint: Cell<u64>,
    pub base: RefCell<Option<PathBuf>>,
    pub range: Cell<NSRange>,
    /// The widest this image may be drawn in its column.
    pub limit: Cell<f64>,
    /// This image's block and the boundaries it can move to, set when a drag starts.
    pub(super) targets: RefCell<(usize, Vec<DropAnchor>)>,
    pub(super) preview: RefCell<Option<Retained<NSTextView>>>,
    pub drag: Cell<Option<(NSPoint, NSRect, Option<ResizeHandle>)>>,
}
define_class!(
    #[unsafe(super(NSImageView, NSControl, NSView, NSResponder))]
    #[name = "StologyInlineMarkdownImage"]
    #[thread_kind = MainThreadOnly]
    #[ivars = ImageState]
    pub(super) struct InlineImage;
    impl InlineImage {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {true}
        #[unsafe(method(drawRect:))]
        fn draw(&self, dirty: NSRect) { unsafe {
            if self.ivars().selected.get() {
                if let Some(image) = self.image() {
                    image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                        NSInsetRect(self.bounds(),SELECTION_MARGIN,SELECTION_MARGIN), NSRect::ZERO,
                        NSCompositingOperation::SourceOver,1.,true,None);
                }
                draw_resize_handles(self.bounds().size);
            } else {
                let _: () = msg_send![super(self),drawRect:dirty];
            }
        }}
        #[unsafe(method(viewDidMoveToWindow))]
        fn moved_to_window(&self) { unsafe {
            let _: () = msg_send![super(self), viewDidMoveToWindow];
            if self.window().is_none() && self.ivars().drag.take().is_some() {
                self.clear_preview();
                self.show_anchor(None);
                INTERACTING.with(|v| v.set(false));
            }
        }}
        #[unsafe(method(resetCursorRects))]
        fn reset_cursors(&self) {unsafe {
            if self.ivars().text.load().is_some_and(|t|t.isEditable()) {
                let bounds=self.bounds();
                self.addCursorRect_cursor(bounds,&NSCursor::openHandCursor());
                for handle in ResizeHandle::ALL {
                    self.addCursorRect_cursor(handle.rect(bounds.size),&resize_cursor(handle));
                }
            }
        }}
        // A press, a drag and a release run under `guarded` like the editor's
        // own entry points: a panic that unwound into AppKit would end the app.
        #[unsafe(method(mouseDown:))]
        fn down(&self,event:&NSEvent) {guarded((),||unsafe {
            let Some(text)=self.ivars().text.load() else {return;};
            if !text.isEditable() {return;}
            if event.clickCount()==2 && self.open_diagram(){return;}
            if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
                editor.clear_block_selection();
            }
            select_image(&text, Some(self.ivars().link.borrow().bytes.start));
            let p=self.convertPoint_fromView(event.locationInWindow(),None);
            let resize=resize_handle(p,self.bounds().size);
            if resize.is_none() { *self.ivars().targets.borrow_mut() = drop_anchors(&text, &self.ivars().link.borrow()); }
            self.ivars().drag.set(Some((text.convertPoint_fromView(event.locationInWindow(),None),self.content_frame(),resize)));
            INTERACTING.with(|v|v.set(true));
            if let Some(handle)=resize {resize_cursor(handle).set();} else {NSCursor::closedHandCursor().set();}
        })}
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self,event:&NSEvent) {guarded((),||unsafe {
            let Some((start,original,resize))=self.ivars().drag.get() else {return;};
            let Some(text)=self.ivars().text.load() else {return;};
            if resize.is_none() { text.autoscroll(event); }
            let delta=text.convertPoint_fromView(event.locationInWindow(),None);
            let max_width=(text.bounds().size.width-2.0*EDITOR_INSET-8.0).max(80.0);
            let mut frame=original;
            if let Some(handle)=resize {
                // The Markdown paragraph stays vertically anchored while its size changes.
                frame=resized_frame(original,handle,delta.x-start.x,delta.y-start.y,max_width);
                let limit=self.ivars().limit.get().max(32.0);
                if frame.size.width>limit {
                    let height=frame.size.height*limit/frame.size.width;
                    if handle.left() { frame.origin.x+=frame.size.width-limit; }
                    frame.size=NSSize::new(limit,height);
                }
            } else {
                if (delta.x-start.x).hypot(delta.y-start.y) < 3. { self.clear_preview(); self.set_content_frame(original); self.show_anchor(None); return; }
                frame.origin.y=(original.origin.y+delta.y-start.y).clamp(text.textContainerOrigin().y,text.bounds().size.height.max(text.textContainerOrigin().y));
                self.show_anchor(self.target(original,frame));
                frame.origin.x=(original.origin.x+delta.x-start.x).clamp(EDITOR_INSET,EDITOR_INSET+(max_width-frame.size.width).max(0.0));
            }
            let changed = self.content_frame() != frame;
            self.set_content_frame(frame);
            if resize.is_none() && changed { self.preview_move(&text, original, frame); }
            if let Some(handle)=resize {resize_cursor(handle).set();} else {NSCursor::closedHandCursor().set();}
            let _: ()=msg_send![self,setNeedsDisplay:true];
        })}
        #[unsafe(method(mouseUp:))]
        fn up(&self,_event:&NSEvent) {guarded((),||unsafe {
            let _keep=Retained::retain(self as *const Self as *mut Self);
            let drag=self.ivars().drag.replace(None);
            INTERACTING.with(|v|v.set(false));
            let Some((_,original,resize))=drag else {return;};
            let frame=self.content_frame();
            self.clear_preview();
            self.show_anchor(None);
            if frame!=original {
                if !self.commit_layout(original, frame, resize.is_none()) { self.set_content_frame(original); }
            }
            else if let Some(text)=self.ivars().text.load() {
                // Put the caret in the block after the image, not its concealed syntax.
                let source = super::current_source(&text);
                let note=note_structure(&source);
                let after=note_blocks::block_at(&note,self.ivars().link.borrow().bytes.start).map_or(source.len(),|i|note[i].bytes.end);
                text.setSelectedRange(NSRange::new(source[..after].encode_utf16().count(),0));
                if let Some(window)=text.window(){window.makeFirstResponder(Some(&text));}
            }
        })}
        #[unsafe(method(rightMouseDown:))]
        fn right_down(&self,event:&NSEvent) {unsafe {
            let _keep=Retained::retain(self as *const Self as *mut Self);
            INTERACTING.with(|v|v.set(true));
            if let Some(menu)=self.attachment_menu() {
                let point=self.convertPoint_fromView(event.locationInWindow(),None);
                menu.popUpMenuPositioningItem_atLocation_inView(None,point,Some(self));
            }
            INTERACTING.with(|v|v.set(false));
        }}
        #[unsafe(method(menuForEvent:))]
        fn menu(&self,_event:&NSEvent)->*mut NSMenu {unsafe {
            self.attachment_menu().map_or(std::ptr::null_mut(),Retained::autorelease_return)
        }}
        #[unsafe(method(editDiagram:))]
        fn edit_diagram(&self,_sender:Option<&AnyObject>) {self.open_diagram();}
        #[unsafe(method(deleteImage:))]
        fn delete(&self,_sender:Option<&AnyObject>) {unsafe {self.replace("");}}
        #[unsafe(method(placeImage:))]
        fn place(&self,item:&NSMenuItem) {unsafe {
            let placement=[Placement::Full,Placement::Left,Placement::Right][item.tag().clamp(0,2) as usize];
            let placed_str = {
                let link = self.ivars().link.borrow();
                placed(&link, link.width.unwrap_or(self.content_frame().size.width), placement)
            };
            self.replace(&placed_str);
        }}

    }
);
impl InlineImage {
    fn attachment_menu(&self)->Option<Retained<NSMenu>> {
        if !self.ivars().text.load().is_some_and(|t|t.isEditable()){return None}
        let mtm=MainThreadMarker::new().unwrap();
        let menu=NSMenu::new(mtm);
        menu.setAllowsContextMenuPlugIns(false);
        let add=|title:&str,symbol:&str,action| unsafe {
            let item=NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm),&NSString::from_str(title),Some(action),&NSString::new());
            item.setImage(super::menu_symbol(symbol).as_deref());
            item.setTarget(Some(self));menu.addItem(&item);
        };
        let current=placement(&self.ivars().link.borrow());
        for (tag,(title,value)) in [("한 줄 전체",Placement::Full),("왼쪽에 배치",Placement::Left),("오른쪽에 배치",Placement::Right)].into_iter().enumerate() {
            add(title,super::placement_symbol(value),sel!(placeImage:));
            if let Some(item)=menu.itemAtIndex(tag as isize) {
                item.setTag(tag as isize);
                item.setState(if current==value {1} else {0});
            }
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        if self.diagram_link().is_some(){add("편집","pencil",sel!(editDiagram:));}
        add("삭제","trash",sel!(deleteImage:));unsafe{super::menu_icons::inline(&menu);}Some(menu)
    }
    pub(super) fn content_frame(&self)->NSRect{
        if self.ivars().selected.get(){NSInsetRect(self.frame(),SELECTION_MARGIN,SELECTION_MARGIN)}else{self.frame()}
    }
    pub(super) fn set_content_frame(&self,frame:NSRect){
        self.setFrame(if self.ivars().selected.get(){NSInsetRect(frame,-SELECTION_MARGIN,-SELECTION_MARGIN)}else{frame});
    }
    pub(super) fn set_content_origin(&self, origin: NSPoint) {
        let target = if self.ivars().selected.get() {
            NSPoint::new(origin.x - SELECTION_MARGIN, origin.y - SELECTION_MARGIN)
        } else {
            origin
        };
        if self.frame().origin != target {
            self.setFrameOrigin(target);
        }
    }
    pub(super) fn sync_selection(&self) {
        let selected=self.ivars().text.load().is_some_and(|text|text.isEditable() &&
            text.downcast_ref::<MarkdownEditor>().is_some_and(|editor|editor.ivars().selected_image.get()==Some(self.ivars().link.borrow().bytes.start)));
        if selected!=self.ivars().selected.get() {
            let content=self.content_frame();
            self.ivars().selected.set(selected);
            self.set_content_frame(content);
            NSView::setNeedsDisplay(self,true);
            if let Some(w)=self.window(){w.invalidateCursorRectsForView(self);}
        }
    }
    pub(super) fn diagram_link(&self)->Option<String>{
        let link = self.ivars().link.borrow();
        is_diagram_link(&link.destination).then(|| link.destination.clone())
    }
    fn open_diagram(&self)->bool{
        let Some(id)=self.diagram_link() else{return false};
        if let Some(open)=DIAGRAM_OPEN.with(Cell::get){open(&id);return true}
        false
    }
    fn target(&self, original: NSRect, frame: NSRect) -> Option<DropAnchor> {
        if (frame.origin.y - original.origin.y).abs() < 3. { return None; }
        let targets = self.ivars().targets.borrow();
        let (own, anchors) = (targets.0, &targets.1);
        let target = anchors.iter().rev().find(|a| a.top <= frame.origin.y + 0.5)
            .or_else(|| anchors.first()).copied()?;
        // In front of itself or of the block after it, the image does not move.
        (target.index != own && target.index != own + 1).then_some(target)
    }
    fn show_anchor(&self, target: Option<DropAnchor>) {
        if let Some(text) = self.ivars().text.load() {
            if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
                let y = target.map(|a| a.top);
                if editor.ivars().image_drop_line.replace(y) != y { text.setNeedsDisplay(true); }
            }
        }
    }
    fn clear_preview(&self) {
        if let Some(view) = self.ivars().preview.borrow_mut().take() { view.removeFromSuperview(); }
    }
    unsafe fn preview_move(&self, text: &NSTextView, original: NSRect, frame: NSRect) {
        let source = text.string().to_string();
        let Some((source, selected)) = self.layout_edit(&source, original, frame, true) else {
            self.clear_preview();
            return;
        };
        let mut preview = self.ivars().preview.borrow_mut();
        let view = preview.get_or_insert_with(|| {
            let (scroll, view) = make_editor(text.bounds());
            scroll.setDocumentView(None);
            view.setAllowsUndo(false);
            view.setFrame(text.bounds());
            text.addSubview(&view);
            view
        });
        view.setString(&NSString::from_str(&source));
        if let Some(editor) = view.downcast_ref::<MarkdownEditor>() {
            editor.ivars().selected_image.set(Some(selected));
        }
        render_markdown(view, self.ivars().base.borrow().as_deref(), None);
        if let Some(editor) = view.downcast_ref::<MarkdownEditor>() {
            let line = self.target(original, frame).and_then(|_|
                layout_fragment_rect(view, source[..selected].encode_utf16().count()));
            editor.ivars().image_drop_line.set(line.map(|r| r.origin.y));
            view.setNeedsDisplay(true);
        }
    }
    /// The note after this drag and where the image's link starts in it.
    /// Moving picks a side from the image's centre and a block boundary from
    /// its top; resizing only stores the new width.
    unsafe fn layout_edit(&self, source: &str, original: NSRect, frame: NSRect, moving: bool)
        -> Option<(String, usize)> {
        if fingerprint(source) != self.ivars().fingerprint.get() { return None; }
        let text = self.ivars().text.load()?;
        let link = self.ivars().link.borrow();
        let current = placement(&link);
        if !moving {
            let mut result = source.to_owned();
            result.replace_range(link.bytes.clone(), &placed(&link, frame.size.width, current));
            return (result != source).then_some((result, link.bytes.start));
        }
        let note = note_structure(source);
        let own = note_blocks::block_at(&note, link.bytes.start).filter(|i| note[*i].kind == note_blocks::Kind::Image)?;
        let body = (text.bounds().size.width - 2.0 * EDITOR_INSET - 8.0).max(80.0);
        let right = frame.origin.x + frame.size.width / 2.0 - EDITOR_INSET > body / 2.0;
        let side = if right { Placement::Right } else if current == Placement::Right { Placement::Left } else { current };
        // Rewriting the link also normalizes it, so only touch it for a new side.
        let mut result = if side == current { source.to_owned() } else { with_placement(source, &note[own], side, original.size.width)? };
        let mut selected = link.bytes.start;
        if let Some(target) = self.target(original, frame) {
            // Only the link changed length, so the same block indices apply.
            // An image moved away alone leaves its column behind.
            let (blocks, rows) = super::note_rows(&result);
            let (moved, landed) = super::moved_blocks(&result, &blocks, &rows, &[own], Some(target.index), None)?;
            selected = landed.start + moved[landed].find("![").unwrap_or(0);
            result = moved;
        }
        (result != source).then_some((result, selected))
    }
    unsafe fn commit_layout(&self, original: NSRect, frame: NSRect, moving: bool) -> bool {
        let Some(text) = self.ivars().text.load() else { return false };
        let source = super::current_source(&text);
        let Some((result, selected)) = self.layout_edit(&source, original, frame, moving) else { return false };
        let (span, replacement) = note_blocks::edit_span(&source, &result);
        self.replace_range(replacement, utf16_range(&source, span));
        select_image(&text, Some(selected));
        true
    }
    unsafe fn replace(&self, replacement: &str) {
        self.replace_range(replacement, self.ivars().range.get());
    }
    unsafe fn replace_range(&self, replacement: &str, old: NSRange) {
        let _keep = Retained::retain(self as *const Self as *mut Self);
        let Some(text) = self.ivars().text.load() else {
            return;
        };
        if !text.isEditable() {
            return;
        }
        let marked: bool = msg_send![&*text, hasMarkedText];
        if marked || fingerprint(&super::current_source(&text)) != self.ivars().fingerprint.get() {
            return;
        }
        let selection: NSRange = msg_send![&*text, selectedRange];
        let scroll = text.visibleRect().origin;

        let delta = replacement.encode_utf16().count() as isize - old.length as isize;
        INTERACTING.with(|v| v.set(false));
        text.breakUndoCoalescing();
        // A move or a placement brings its side counts along.
        let _counted = super::SideCounted::begin();
        super::own_insert(&text, replacement, old);
        text.breakUndoCoalescing();
        let restored = if selection.location >= old.location + old.length {
            NSRange::new(
                selection.location.saturating_add_signed(delta),
                selection.length,
            )
        } else if selection.location >= old.location {
            NSRange::new(old.location + replacement.encode_utf16().count(), 0)
        } else {
            selection
        };
        text.setSelectedRange(restored);
        style_with_base(&text, self.ivars().base.borrow().as_deref());
        if let Some(window) = text.window() {
            window.makeFirstResponder(Some(&text));
        }
        text.scrollPoint(scroll);
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    #[test]
    fn expanded_targets_cover_eight_directions_without_stealing_move_area() {
        let size = NSSize::new(300.0, 180.0);
        for (point, handle) in [
            (NSPoint::new(44., 44.), ResizeHandle::TopLeft),
            (NSPoint::new(256., 44.), ResizeHandle::TopRight),
            (NSPoint::new(44., 136.), ResizeHandle::BottomLeft),
            (NSPoint::new(256., 136.), ResizeHandle::BottomRight),
            (NSPoint::new(150., 150.), ResizeHandle::Bottom),
            (NSPoint::new(150., 30.), ResizeHandle::Top),
            (NSPoint::new(30., 90.), ResizeHandle::Left),
            (NSPoint::new(270., 90.), ResizeHandle::Right),
        ] {
            assert_eq!(resize_handle(point, size), Some(handle));
        }
        assert_eq!(resize_handle(NSPoint::new(150., 90.), size), None);
        assert_eq!(
            resize_handle(NSPoint::new(16., 10.), NSSize::new(32., 20.)),
            None
        );
        assert_eq!(resize_handle(NSPoint::new(-1., -1.), size), None);
    }
    #[test]
    fn all_handles_resize_in_their_own_direction_and_preserve_ratio() {
        let original = NSRect::new(
            NSPoint::new(EDITOR_INSET + 150., 80.),
            NSSize::new(240., 144.),
        );
        for handle in ResizeHandle::ALL {
            let dx = if handle.left() { -40. } else { 40. };
            let dy = if handle.top() { -24. } else { 24. };
            let resized = resized_frame(original, handle, dx, dy, 800.);
            assert!((resized.size.width - 280.).abs() < 0.0001, "{handle:?}");
            assert!((resized.size.height / resized.size.width - 0.6).abs() < 0.0001);
            assert_eq!(
                resized.origin.y, original.origin.y,
                "Markdown paragraph remains anchored"
            );
            if handle.left() {
                assert!(
                    (resized.origin.x + resized.size.width
                        - original.origin.x
                        - original.size.width)
                        .abs()
                        < 0.0001
                );
            } else {
                assert_eq!(resized.origin.x, original.origin.x);
            }
            let vertical = resized_frame(original, handle, 0., dy, 800.);
            if matches!(handle, ResizeHandle::Left | ResizeHandle::Right) {
                assert_eq!(vertical, original, "side handles ignore perpendicular motion");
            } else {
                assert!(vertical.size.width > original.size.width, "vertical-only {handle:?}");
            }
            if matches!(handle, ResizeHandle::Top | ResizeHandle::Bottom) {
                assert_eq!(resized_frame(original, handle, dx, 0., 800.), original);
            }
        }
    }
    #[test]
    fn resize_stays_inside_editor_and_never_flips() {
        let original = NSRect::new(
            NSPoint::new(EDITOR_INSET + 40., 80.),
            NSSize::new(240., 144.),
        );
        for handle in ResizeHandle::ALL {
            for motion in [-10000., 10000.] {
                let resized = resized_frame(original, handle, motion, motion, 600.);
                assert!(resized.size.width >= 32.);
                assert!(resized.origin.x >= EDITOR_INSET);
                assert!(resized.origin.x + resized.size.width <= EDITOR_INSET + 600.);
            }
        }
    }
}
