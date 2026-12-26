//! Clipboard attachments and native image controls; all document edits use NSTextView undo.
use super::*;
use objc2_foundation::{NSData, NSInsetRect};
use std::{cell::Cell, os::unix::fs::MetadataExt, rc::Rc};
#[path = "../../shared/image_markdown.rs"]
#[allow(dead_code)]
pub mod markdown;

type DiagramOpener = fn(&str);
pub fn set_diagram_opener(open: DiagramOpener) { DIAGRAM_OPEN.with(|v|v.set(Some(open))); }
type Importer = fn(&[u8], &str) -> Result<(String, PathBuf), String>;
thread_local! {
    static DIAGRAM_OPEN: Cell<Option<DiagramOpener>> = const {Cell::new(None)};
    static IMPORTER: Cell<Option<Importer>> = const { Cell::new(None) };
    // Keep a small working set when scrolling back. Visible views retain
    // their own images. Offscreen layout needs only the original dimensions.
    static IMAGE_CACHE: RefCell<Vec<(Rc<ImageFile>, Retained<NSImage>)>> = const { RefCell::new(Vec::new()) };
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
const IMAGE_BYTE_LIMIT: usize = 20 * 1024 * 1024;
const IMAGE_TOO_LARGE: &str = "이미지는 20 MiB 이하만 넣을 수 있습니다";
const IMAGE_FILE_ERROR: &str = "PNG·JPEG 그림 파일(20 MiB 이하)만 넣을 수 있습니다";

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
    // The paragraph pins a left-aligned picture to the inset. Its left
    // handles must still be able to grow it into the room on the right.
    let limit = max_width - (original.origin.x - EDITOR_INSET);
    let width = (original.size.width + change).clamp(32.0, limit.max(32.0));
    NSRect::new(
        NSPoint::new(
            if handle.left() {
                (original.origin.x + original.size.width - width).max(EDITOR_INSET)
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

/// Layout outlives the bitmap. Keep a weak link to any picture currently
/// on screen so even a large grid of small images can reuse its views.
pub(super) struct ImageFile {
    pub(super) path: PathBuf,
    inode: u64,
    bytes: u64,
    modified: Option<std::time::SystemTime>,
    changed: (i64, i64),
    pub(super) natural: NSSize,
    image: RefCell<Weak<NSImage>>,
}

impl ImageFile {
    pub(super) unsafe fn measure(path: PathBuf, previous: Option<&Rc<Self>>) -> Option<Rc<Self>> {
        let metadata = std::fs::metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() > IMAGE_BYTE_LIMIT as u64 {
            return None;
        }
        let (inode, bytes, modified) = (metadata.ino(), metadata.len(), metadata.modified().ok());
        // Permissions or content may have changed while an offscreen image
        // had no bitmap. An importer can also restore the old mtime.
        let changed = (metadata.ctime(), metadata.ctime_nsec());
        let matches = |file: &Self| {
            file.inode == inode && file.bytes == bytes && file.modified == modified
                && file.changed == changed && file.path == path
        };
        if let Some(file) = previous.filter(|file| matches(file)) {
            return Some(file.clone());
        }
        if let Some(file) = IMAGE_CACHE.with(|cache| {
            cache.borrow().iter().rev().find(|(file, _)| matches(file)).map(|(file, _)| file.clone())
        }) {
            return Some(file);
        }
        let image = read_image(&path, bytes)?;
        let natural = image.size();
        if !(natural.width > 0.0 && natural.height > 0.0) {
            return None;
        }
        let file = Rc::new(Self {
            path, inode, bytes, modified, changed, natural, image: RefCell::new(Weak::new(&*image)),
        });
        file.keep(image);
        Some(file)
    }

    pub(super) unsafe fn visible(self: &Rc<Self>) -> Option<Retained<NSImage>> {
        if let Some(image) = self.image.borrow().load() {
            return Some(image);
        }
        let image = read_image(&self.path, self.bytes)?;
        self.image.replace(Weak::new(&*image));
        self.keep(image.clone());
        Some(image)
    }

    fn keep(self: &Rc<Self>, image: Retained<NSImage>) {
        IMAGE_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            cache.retain(|(file, _)| file.path != self.path);
            if cache.len() >= 16 {
                cache.remove(0);
            }
            cache.push((self.clone(), image));
        });
    }
}

/// A diagram may be overwritten within the same timestamp and byte count.
pub(super) fn invalidate_image(path: &Path) {
    IMAGE_CACHE.with(|cache| cache.borrow_mut().retain(|(file, _)| file.path != path));
}

unsafe fn read_image(path: &Path, bytes: u64) -> Option<Retained<NSImage>> {
    let owned = path.parent().and_then(Path::file_name).is_some_and(|name| name == ".diagram")
        && path.file_name().and_then(|n| n.to_str()).is_some_and(markdown::diagram_filename);
    if owned && bytes <= stology_core::diagram_svg::LIMIT as u64 {
        if let Some((diagram, title)) = std::fs::read_to_string(path).ok()
            .and_then(|svg| stology_core::diagram_svg::Diagram::read(&svg).ok())
        {
            let image = diagram_paint::image(diagram);
            image.setAccessibilityDescription(Some(&NSString::from_str(&title)));
            return Some(image);
        }
    }
    NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path.to_str()?))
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
        let Some(path) = file_path(&url) else { return false };
        encoded = picture_file(&path);
        if encoded.is_none() {
            if picture_name(&path) {
                show_error(IMAGE_FILE_ERROR);
                return true;
            }
            return false;
        }
    }
    if encoded.is_none() {
        let original = board.dataForType(NSPasteboardTypePNG).map(|data| (data, "png"))
            .or_else(|| board.dataForType(&NSString::from_str("public.jpeg")).map(|data| (data, "jpg")));
        if let Some((data, extension)) = original {
            if data.length() > IMAGE_BYTE_LIMIT {
                show_error(IMAGE_TOO_LARGE);
                return true;
            }
            encoded = Some((data.to_vec(), extension));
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
                    if png.length() > IMAGE_BYTE_LIMIT {
                        show_error(IMAGE_TOO_LARGE);
                        return true;
                    }
                    encoded = Some((png.to_vec(), "png"));
                }
            }
            if encoded.is_none() {
                show_error("이미지를 읽을 수 없습니다");
                return true;
            }
        }
    }
    let Some((bytes, extension)) = encoded else {
        return false;
    };
    match store_picture(&bytes, extension) {
        Ok((destination, base)) => {
            // A failed import must leave the selected blocks intact.
            if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
                editor.open_line_for_blocks();
            }
            let range: NSRange = msg_send![text, selectedRange];
            insert_attachment(text, range, "이미지", &destination, &base, 280.);
        }
        Err(message) => show_error(&message),
    }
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
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= IMAGE_BYTE_LIMIT as u64) {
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

fn picture_name(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        ["png", "jpg", "jpeg"].iter().any(|kind| ext.eq_ignore_ascii_case(kind))
    })
}

/// The files a drag names that are pictures by their names. Nothing is read
/// while the pointer is still moving.
unsafe fn picture_paths(board: &NSPasteboard) -> impl Iterator<Item = PathBuf> {
    let file_url_type = NSString::from_str("public.file-url");
    board.pasteboardItems()
        .into_iter()
        .flatten()
        .filter_map(move |item| item.stringForType(&file_url_type))
        .filter_map(|url| NSURL::URLWithString(&url))
        .filter_map(|url| file_path(&url))
        .filter(|path| picture_name(path))
}

pub(super) unsafe fn has_picture_path(board: &NSPasteboard) -> bool {
    picture_paths(board).next().is_some()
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
    let mut next = None;
    let undo = text.undoManager().filter(|u| u.groupsByEvent() && u.groupingLevel() == 0);
    // Do not hold every full-size file and bitmap until the drag ends.
    for path in picture_paths(board) {
        let stored = objc2::rc::autoreleasepool(|_| {
            let (bytes, extension) = picture_file(&path).ok_or_else(|| IMAGE_FILE_ERROR.to_owned())?;
            store_picture(&bytes, extension)
        });
        match stored {
            Ok((destination, base)) => {
                // All files arrive in one AppKit event. Typing coalescing
                // alone cannot separate the event's top-level undo group.
                if let Some(undo) = undo.as_ref().filter(|u| next.is_some() && u.groupingLevel() == 1) {
                    undo.endUndoGrouping();
                    undo.beginUndoGrouping();
                }
                let range = next.unwrap_or_else(|| with_text_model(text, |source| {
                    let at = byte_for_utf16(source, index);
                    let landing = drop_position(source, at);
                    NSRange::new(utf16_offset(source, landing), 0)
                }));
                let markup = attachment_markup("이미지", &destination, 280.);
                next = Some(insert_markup(text, range, &markup, &base, next.is_some()));
            }
            Err(message) => show_error(&message),
        }
    }
    if next.is_none() { return false; }
    if let Some(window) = text.window() {
        window.makeFirstResponder(Some(text));
    }
    true
}

/// Put a dropped picture after the whole block, including a code fence or
/// table. A blank line at the pointer is its own target.
fn drop_position(source: &str, at: usize) -> usize {
    let block = note_structure(source).into_iter().find(|b| b.bytes.contains(&at));
    block.map_or(at, |block| {
        block.bytes.start + source[block.bytes].trim_end_matches(['\r', '\n']).len()
    })
}

/// Keep one encoded picture with the note's attachments. Says why when it
/// cannot: the link to write and the folder the link is relative to.
unsafe fn store_picture(bytes: &[u8], extension: &str) -> Result<(String, PathBuf), String> {
    if bytes.len() > IMAGE_BYTE_LIMIT {
        return Err(IMAGE_TOO_LARGE.into());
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
    let selection: NSRange = msg_send![text, selectedRange];
    let markup = attachment_markup("이미지", &destination, 280.);
    let (on_empty_line, edit, range) = with_text_model(text, |source| {
        let caret = byte_for_utf16(source, selection.location + selection.length);
        let line = source[..caret].rfind('\n').map_or(0, |n| n + 1)
            ..source[caret..].find('\n').map_or(source.len(), |n| caret + n);
        let under = picture_landing(source, &note_structure(source), &images_cached(source), caret);
        let edit = after_code(source, under..under, &markup)
            .unwrap_or_else(|| note_block_edit(source, under, &markup, markup.len()));
        let range = utf16_range(source, edit.range.clone());
        (source[line].trim().is_empty(), edit, range)
    });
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

/// A picture is a sibling of a code block. Keep the original code and both
/// delimiter lines intact, including quote marks or list indentation.
fn after_code(source: &str, selection: Range<usize>, markup: &str) -> Option<markdown_input::Edit> {
    let (end, missing_close) = markdown_input::picture_after_code(source, selection)?;
    let newline = if source[..end].ends_with("\r\n") || (end == source.len() && source.contains("\r\n")) {
        "\r\n"
    } else {
        "\n"
    };
    let mut replacement = String::new();
    if !source[..end].ends_with('\n') { replacement.push_str(newline); }
    if let Some(close) = missing_close {
        replacement.push_str(&close);
        replacement.push_str(newline);
    }
    let separator = source[end..].split_inclusive('\n').next()
        .filter(|line| line.trim().is_empty() && line.ends_with('\n'));
    replacement.push_str(separator.unwrap_or(newline));
    replacement.push_str(&markup.replace('\n', newline));
    Some(markdown_input::Edit {
        range: end..end + separator.map_or(0, str::len),
        caret: end + replacement.len(),
        replacement,
    })
}

fn attachment_edit(
    source: &str, range: Range<usize>, markup: &str, literal: bool,
) -> markdown_input::Edit {
    let (head, tail) = (&source[..range.start], &source[range.end..]);
    if !literal {
        if let Some(edit) = after_code(source, range.clone(), markup) {
            return edit;
        }
        // Reuse the current line ending and any separator already there.
        // Inserting two new breaks before them would open phantom rows.
        if range.is_empty() && (tail.is_empty() || tail.starts_with(['\n', '\r'])) {
            return note_block_edit(source, range.start, markup, markup.len());
        }
    }
    let prefix = if !head.is_empty() && !head.ends_with('\n') { "\n\n" } else { "" };
    let mut replacement = format!("{prefix}{markup}");
    if source.contains("\r\n") { replacement = replacement.replace('\n', "\r\n"); }
    markdown_input::Edit { caret: range.start + replacement.len(), range, replacement }
}

pub(super) unsafe fn insert_attachment(
    text: &NSTextView, range: NSRange, alt: &str, destination: &str, base: &Path, width: f64,
) {
    insert_markup(text, range, &attachment_markup(alt, destination, width), base, false);
}

/// Return the insertion point for the next picture in a batch, before the
/// caret can snap across any other concealed image or table. A second file
/// follows the first even if a new code block starts at that exact offset.
unsafe fn insert_markup(
    text: &NSTextView, range: NSRange, markup: &str, base: &Path, continuing_drop: bool,
) -> NSRange {
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        *editor.ivars().base_directory.borrow_mut() = Some(base.to_owned());
    }
    let (range, edit) = with_text_model(text, |source| {
        let bytes = byte_for_utf16(source, range.location)..byte_for_utf16(source, range.location + range.length);
        let edit = attachment_edit(source, bytes, markup, continuing_drop || raw_editor(text));
        (utf16_range(source, edit.range.clone()), edit)
    });
    let caret = edit.caret - edit.range.start;
    let next = NSRange::new(range.location + edit.replacement[..caret].encode_utf16().count(), 0);
    text.breakUndoCoalescing();
    super::own_insert(text, &edit.replacement, range);
    if caret != edit.replacement.len() { text.setSelectedRange(next); }
    text.breakUndoCoalescing();
    style_with_base(text, Some(base));
    next
}

fn show_error(message: &str) {
    super::notice(&format!("이미지를 넣지 못했습니다 · {message}"));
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
    image.remove_picture();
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
struct DropAnchor {
    index: usize,
    top: f64,
}

pub(super) struct DropTargets {
    bounds: NSRect,
    anchors: Vec<DropAnchor>,
}

/// All pointer positions that place the picture on the same side and before
/// the same block have exactly the same preview.
#[derive(Clone, Copy, PartialEq)]
struct Destination {
    side: Placement,
    before: Option<usize>,
}

pub(super) struct MovePreview {
    destination: Destination,
    original_generation: u64,
    view: Retained<NSTextView>,
    selected: usize,
    // Share the preview editor's immutable snapshot until mouse-up.
    source: std::sync::Arc<String>,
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
    pub(super) targets: RefCell<Option<DropTargets>>,
    pub(super) preview: RefCell<Option<MovePreview>>,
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
                self.ivars().targets.take();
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
            // Hit-test the same bounds that supplied the hover cursor.
            // Selecting first adds a margin and turns edge clicks into moves.
            let p=self.convertPoint_fromView(event.locationInWindow(),None);
            let resize=resize_handle(p,self.bounds().size);
            select_image(&text, Some(self.ivars().link.borrow().bytes.start));
            self.ivars().targets.take();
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
            if (delta.x-start.x).hypot(delta.y-start.y) < 3. {
                self.clear_preview();
                self.set_content_frame(original);
                self.show_anchor(None);
                return;
            }
            let max_width=(text.bounds().size.width-2.0*EDITOR_INSET-8.0).max(80.0);
            let mut frame=original;
            if let Some(handle)=resize {
                // The Markdown paragraph stays vertically anchored while its size changes.
                let right = original.origin.x - EDITOR_INSET + self.ivars().limit.get();
                frame = resized_frame(original, handle, delta.x-start.x, delta.y-start.y, max_width.min(right));
            } else {
                frame.origin.y=(original.origin.y+delta.y-start.y).clamp(text.textContainerOrigin().y,text.bounds().size.height.max(text.textContainerOrigin().y));
                frame.origin.x=(original.origin.x+delta.x-start.x).clamp(EDITOR_INSET,EDITOR_INSET+(max_width-frame.size.width).max(0.0));
                let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return };
                if !self.preview_move(editor, original, frame, max_width) { return; }
            }
            if self.content_frame() == frame { return; }
            self.set_content_frame(frame);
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
            let preview=self.clear_preview();
            self.ivars().targets.take();
            self.show_anchor(None);
            if frame!=original {
                let changed = if resize.is_some() {
                    let markup = {
                        let link = self.ivars().link.borrow();
                        placed(&link, frame.size.width, placement(&link))
                    };
                    let selected = self.ivars().link.borrow().bytes.start;
                    self.replace_range(&markup, self.ivars().range.get(), Some(selected))
                } else {
                    preview.is_some_and(|preview| self.commit_move(&preview))
                };
                if !changed { self.set_content_frame(original); }
            }
            else if let Some(text)=self.ivars().text.load() {
                // Put the caret in the block after the image, not its concealed syntax.
                let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return };
                let model = editor.document_model();
                if model.fingerprint != self.ivars().fingerprint.get() { return; }
                let after = self.image_block(&model)
                    .map_or(self.ivars().link.borrow().bytes.end, |i| model.ast().blocks[i].bytes.end);
                text.setSelectedRange(NSRange::new(model.offsets.utf16_offset(after),0));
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
        fn menu(&self,_event:&NSEvent)->*mut NSMenu {
            self.attachment_menu().map_or(std::ptr::null_mut(),Retained::autorelease_return)
        }
        #[unsafe(method(editDiagram:))]
        fn edit_diagram(&self,_sender:Option<&AnyObject>) {self.open_diagram();}
        #[unsafe(method(deleteImage:))]
        fn delete(&self,_sender:Option<&AnyObject>) {guarded((), || unsafe { self.remove_picture(); })}
        #[unsafe(method(placeImage:))]
        fn place(&self,item:&NSMenuItem) {unsafe {
            let placement=[Placement::Full,Placement::Left,Placement::Right][item.tag().clamp(0,2) as usize];
            let placed_str = {
                let link = self.ivars().link.borrow();
                placed(&link, link.width.unwrap_or(self.content_frame().size.width), placement)
            };
            self.replace_range(&placed_str, self.ivars().range.get(), None);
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
    /// Inline pictures may be resized but must stay in their sentence.
    fn image_block(&self, model: &DocumentModel) -> Option<usize> {
        if model.fingerprint != self.ivars().fingerprint.get() { return None; }
        let ast = model.ast();
        let start = self.ivars().link.borrow().bytes.start;
        let own = ast.blocks.partition_point(|b| b.bytes.end <= start);
        let block = ast.blocks.get(own)?;
        (block.kind == note_blocks::Kind::Image && block.bytes.contains(&start)).then_some(own)
    }
    unsafe fn target(
        &self, editor: &MarkdownEditor, model: &DocumentModel, own: usize, original: NSRect, y: f64,
    ) -> Option<DropAnchor> {
        if (y - original.origin.y).abs() < 3. { return None; }
        // Only vertical movement needs block geometry. Re-measure after
        // autoscroll leaves the laid-out part of a long note.
        let mut targets = self.ivars().targets.borrow_mut();
        let visible = editor.visibleRect();
        let top = visible.origin.y - editor.textContainerOrigin().y;
        if targets.as_ref().is_none_or(|t| {
            top.max(0.) < t.bounds.origin.y
                || top + visible.size.height > t.bounds.origin.y + t.bounds.size.height
        }) {
            let ast = model.ast();
            let boxes = editor.block_boxes(&model.source, &ast.blocks);
            let mut anchors = Vec::new();
            let mut bottom = 0.0_f64;
            for (index, outline) in boxes.iter().enumerate() {
                let Some(outline) = outline else { continue };
                let rect = if index == own { original } else { outline.rect };
                anchors.push(DropAnchor { index, top: rect.origin.y });
                bottom = bottom.max(rect.origin.y + rect.size.height);
            }
            // The last visible block need not be the end of the note.
            if boxes.last().is_some_and(Option::is_some) && unclosed_code(model).is_none() {
                anchors.push(DropAnchor { index: boxes.len(), top: bottom });
            }
            *targets = Some(DropTargets { bounds: visible_container_bounds(editor), anchors });
        }
        let anchors = &targets.as_ref()?.anchors;
        let target = anchors.iter().rev().find(|a| a.top <= y + 0.5)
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
    fn clear_preview(&self) -> Option<MovePreview> {
        let preview = self.ivars().preview.take()?;
        preview.view.removeFromSuperview();
        Some(preview)
    }
    unsafe fn preview_move(
        &self, text: &MarkdownEditor, original: NSRect, frame: NSRect, body: f64,
    ) -> bool {
        let model = text.document_model();
        let Some(own) = self.image_block(&model) else { return false };
        let _guard = DocumentModelGuard::push(model.clone());
        let target = self.target(text, &model, own, original, frame.origin.y);
        self.show_anchor(target);
        let current = placement(&self.ivars().link.borrow());
        let side = if (frame.origin.x - original.origin.x).abs() < 3. {
            current
        } else if frame.origin.x + frame.size.width / 2.0 - EDITOR_INSET > body / 2.0 {
            Placement::Right
        } else if current == Placement::Right {
            Placement::Left
        } else {
            current
        };
        let destination = Destination { side, before: target.map(|a| a.index) };
        if self.ivars().preview.borrow().as_ref().is_some_and(|p| {
            p.destination == destination && p.original_generation == model.edit_generation
        }) {
            return true;
        }
        let Some((source, selected)) = self.move_edit(&model.source, own, destination, original.size.width) else {
            self.clear_preview();
            return true;
        };
        let view = if let Some(previous) = self.ivars().preview.take() {
            previous.view
        } else {
            let (scroll, view) = make_editor(text.bounds());
            scroll.setDocumentView(None);
            view.setAllowsUndo(false);
            view.setFrame(text.bounds());
            text.addSubview(&view);
            view
        };
        let Some(editor) = view.downcast_ref::<MarkdownEditor>() else {
            view.removeFromSuperview();
            return false;
        };
        view.setString(&NSString::from_str(&source));
        editor.ivars().selected_image.set(Some(selected));
        render_markdown(&view, self.ivars().base.borrow().as_deref(), None);
        let rendered = editor.document_model();
        if *rendered.source != source {
            view.removeFromSuperview();
            return false;
        }
        let line = target.and_then(|_| layout_fragment_rect(&view, rendered.offsets.utf16_offset(selected)));
        editor.ivars().image_drop_line.set(line.map(|r| r.origin.y));
        view.setNeedsDisplay(true);
        self.ivars().preview.replace(Some(MovePreview {
            destination, original_generation: model.edit_generation, view, selected,
            source: rendered.source.clone(),
        }));
        true
    }
    /// The note after the move and where the image's link starts in it.
    fn move_edit(&self, source: &str, own: usize, destination: Destination, width: f64)
        -> Option<(String, usize)> {
        let link = self.ivars().link.borrow();
        // Rewriting the link also normalizes it, so only touch it for a new side.
        let placed_source = (destination.side != placement(&link)).then(|| {
            let mut result = source.to_owned();
            result.replace_range(link.bytes.clone(), &placed(&link, link.width.unwrap_or(width), destination.side));
            result
        });
        let Some(target) = destination.before else {
            return placed_source.map(|result| (result, link.bytes.start));
        };
        // Only the link changed length, so the same block indices apply.
        // An image moved away alone leaves its column behind.
        let result = placed_source.as_deref().unwrap_or(source);
        let (blocks, rows) = super::note_rows(result);
        let (moved, landed) = super::moved_blocks(result, &blocks, &rows, &[own], Some(target), None)?;
        let selected = landed.start + moved[landed].find("![")?;
        (moved != source).then_some((moved, selected))
    }
    unsafe fn commit_move(&self, preview: &MovePreview) -> bool {
        let Some(text) = self.ivars().text.load() else { return false };
        let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return false };
        let model = editor.document_model();
        if model.edit_generation != preview.original_generation { return false; }
        let (span, replacement) = note_blocks::edit_span(&model.source, &preview.source);
        self.replace_range(replacement, model.offsets.utf16_range(span), Some(preview.selected))
    }
    /// A standalone picture owns its hidden separator. Leave no phantom
    /// empty lines behind. Inside a sentence remove only the image syntax.
    unsafe fn remove_picture(&self) {
        let Some(text) = self.ivars().text.load() else { return };
        let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return };
        let model = editor.document_model();
        let range = self.image_block(&model).map_or(self.ivars().range.get(), |index| {
            model.offsets.utf16_range(model.ast().blocks[index].bytes.clone())
        });
        self.replace_range("", range, None);
    }
    unsafe fn replace_range(&self, replacement: &str, old: NSRange, selected: Option<usize>) -> bool {
        let _keep = Retained::retain(self as *const Self as *mut Self);
        let Some(text) = self.ivars().text.load() else { return false };
        let Some(editor) = text.downcast_ref::<MarkdownEditor>() else { return false };
        if !text.isEditable() { return false; }
        let marked: bool = msg_send![&*text, hasMarkedText];
        let model = editor.document_model();
        if marked || model.fingerprint != self.ivars().fingerprint.get() {
            return false;
        }
        let start = model.offsets.byte_for_utf16(old.location);
        let end = model.offsets.byte_for_utf16(old.location + old.length);
        if &model.source[start..end] == replacement { return false; }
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
        } else if selection.location >= old.location || selection.location + selection.length > old.location {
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
        if selected.is_some() { select_image(&text, selected); }
        true
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    #[test]
    fn left_edge_can_grow_a_picture_at_the_inset() {
        let original = NSRect::new(NSPoint::new(EDITOR_INSET, 30.), NSSize::new(240., 120.));
        let resized = resized_frame(original, ResizeHandle::Left, -40., 0., 600.);
        assert_eq!(resized.origin, original.origin);
        assert_eq!(resized.size, NSSize::new(280., 140.));
    }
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

#[cfg(test)]
mod insertion_tests {
    use super::*;

    #[test]
    fn dropped_pictures_reuse_the_separator_and_keep_neighboring_blocks_whole() {
        let markup = attachment_markup("이미지", "사진.png", 280.);
        for (input, expected) in [
            ("¦", "NEW\n\n"),
            ("앞 ¦😀\n뒤", "앞 😀\n\nNEW\n\n뒤"),
            ("앞¦\n\n뒤", "앞\n\nNEW\n\n뒤"),
            ("앞\n¦\n뒤", "앞\n\nNEW\n\n뒤"),
            ("앞\n\n¦\n뒤", "앞\n\nNEW\n\n뒤"),
            ("앞¦\r\n\r\n뒤", "앞\r\n\r\nNEW\r\n\r\n뒤"),
            ("![¦앞](a.png)\n\n뒤", "![앞](a.png)\n\nNEW\n\n뒤"),
            ("```rust\n여¦기\n```\n뒤", "```rust\n여기\n```\n\nNEW\n\n뒤"),
            ("| ¦갑 |\n|---|\n| 을 |\n\n뒤", "| 갑 |\n|---|\n| 을 |\n\nNEW\n\n뒤"),
        ] {
            let at = input.find('¦').unwrap();
            let mut source = input.replace('¦', "");
            let landing = drop_position(&source, at);
            let edit = attachment_edit(&source, landing..landing, &markup, false);
            source.replace_range(edit.range, &edit.replacement);
            assert_eq!(source.replace(markup.trim_end(), "NEW"), expected, "{input}");
        }
    }
    #[test]
    fn pictures_belong_after_complete_or_unfinished_code_blocks() {
        let markup = attachment_markup("이미지", "사진.png", 280.);
        for (input, expected) in [
            ("~~~rust\n¦\n~~~\n뒤", "~~~rust\n\n~~~\n\nNEW\n\n뒤"),
            ("~~~rust\n¦", "~~~rust\n~~~\n\nNEW\n\n"),
            ("~~~rust\n첫¦줄\n둘째 줄", "~~~rust\n첫줄\n둘째 줄\n~~~\n\nNEW\n\n"),
            ("- 항목\n  ~~~rust\n  한글¦\n  ~~~\n- 다음", "- 항목\n  ~~~rust\n  한글\n  ~~~\n\nNEW\n\n- 다음"),
            ("> ~~~rust\n> 한글¦\n> ~~~\n뒤", "> ~~~rust\n> 한글\n> ~~~\n\nNEW\n\n뒤"),
            ("> ~~~rust\n> 한글¦", "> ~~~rust\n> 한글\n> ~~~\n\nNEW\n\n"),
        ] {
            for fence in ["~~~", "```"] {
                let input = input.replace("~~~", fence);
                let model = DocumentModel::new_ephemeral(&input.replace('¦', ""));
                let _guard = DocumentModelGuard::push(model.clone());
                let source = &*model.source;
                let at = input.find('¦').unwrap();
                for point in [at, drop_position(source, at)] {
                    let edit = attachment_edit(source, point..point, &markup, false);
                    let mut result = source.clone();
                    result.replace_range(edit.range, &edit.replacement);
                    assert_eq!(result.replace(markup.trim_end(), "NEW"), expected.replace("~~~", fence), "{input}");
                    assert_eq!(markdown::images(&result).len(), 1, "{input}");
                }
            }
        }
    }

    #[test]
    fn picture_paste_preserves_a_selection_inside_one_code_block() {
        let markup = attachment_markup("이미지", "사진.png", 280.);
        for (input, expected) in [
            ("~~~\n¦예전¦\n~~~", "~~~\n예전\n~~~\n\nNEW\n\n"),
            ("~~~\n앞¦예전\n다음¦뒤\n~~~\n본문", "~~~\n앞예전\n다음뒤\n~~~\n\nNEW\n\n본문"),
            ("> ~~~\n> ¦예전\n¦> ~~~", "> ~~~\n> 예전\n> ~~~\n\nNEW\n\n"),
            ("- 항목\n  ~~~\n  ¦예전¦", "- 항목\n  ~~~\n  예전\n  ~~~\n\nNEW\n\n"),
            (
                "1. 위\n   1. 항목\n       ~~~rust\n      ¦예전¦\n      ~~~\n끝",
                "1. 위\n   1. 항목\n       ~~~rust\n      예전\n      ~~~\n\nNEW\n\n끝",
            ),
        ] {
            for newline in ["\n", "\r\n"] {
                let input = input.replace('\n', newline);
                let start = input.find('¦').unwrap();
                let end = input.rfind('¦').unwrap() - '¦'.len_utf8();
                let model = DocumentModel::new_ephemeral(&input.replace('¦', ""));
                let _guard = DocumentModelGuard::push(model.clone());
                let source = &*model.source;
                let edit = attachment_edit(source, start..end, &markup, false);
                let mut result = source.clone();
                result.replace_range(edit.range, &edit.replacement);
                assert_eq!(result.replace(markup.trim_end(), "NEW"), expected.replace('\n', newline));
                assert_eq!(markdown::images(&result).len(), 1);
                assert_eq!(attachment_edit(source, start..end, &markup, true).range, start..end);
            }
        }
    }

    #[test]
    fn picture_paste_still_replaces_whole_blocks_and_selections_outside_code() {
        let source = "앞\n~~~\n예전\n~~~\n뒤";
        let markup = attachment_markup("이미지", "사진.png", 280.);
        let block = source.find("~~~").unwrap()..source.find("뒤").unwrap();
        for selection in [block.clone(), 0..block.end, block.end..source.len(), 0..source.len()] {
            let edit = attachment_edit(source, selection.clone(), &markup, false);
            assert_eq!(edit.range, selection);
            let mut result = source.to_owned();
            result.replace_range(edit.range, &edit.replacement);
            assert_eq!(markdown::images(&result).len(), 1);
        }
    }

    #[test]
    fn paste_in_prose_keeps_both_sides_and_replaces_only_the_selection() {
        let source = "왼쪽😀가운데오른쪽";
        let start = source.find('가').unwrap();
        let end = source.find('오').unwrap();
        let edit = attachment_edit(source, start..end, "![그림](a.png)\n\n", false);
        let mut result = source.to_owned();
        result.replace_range(edit.range, &edit.replacement);
        assert_eq!(result, "왼쪽😀\n\n![그림](a.png)\n\n오른쪽");
        assert_eq!(&result[edit.caret..], "오른쪽");
    }
}
