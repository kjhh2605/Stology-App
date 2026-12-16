//! Photos from a phone into the note being written.
//!
//! The note's menu starts a session: `stology-core --phone-link` serves a
//! page on the Mac's Wi-Fi address, and a QR code of that address is shown
//! beside the note. A photo taken on that page arrives here as a temporary
//! file and goes on the line under the one being written. The session
//! belongs to the note it was started in and ends when that note is left,
//! from the menu, or with the app.
//!
//! The session lives outside the app state: a picture is stored through the
//! image importer, which reads the state itself.
use super::*;
use objc2::DefinedClass;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};

/// How long the code is shown before the writer is told what to check.
const HINT_AFTER: Duration = Duration::from_secs(20);
const CODE_SIDE: f64 = 196.0;
const PANEL_SIZE: NSSize = NSSize::new(264.0, 424.0);

#[link(name = "CoreImage", kind = "framework")]
extern "C" {}

struct Session {
    child: Child,
    input: ChildStdin,
    events: mpsc::Receiver<Value>,
    text: Retained<NSTextView>,
    /// The note the photos belong to. A blank note has none until it is kept.
    document: Option<String>,
    /// Where the menu was opened, in the text view.
    anchor: NSRect,
    waiting: VecDeque<(u64, PathBuf)>,
    /// The code beside the note, its hint, and when it was shown.
    panel: Option<(Retained<NSView>, Retained<NSTextField>, Instant)>,
    closer: Option<Retained<Closer>>,
    connected: bool,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    static NOTE_LEFT: Cell<bool> = const { Cell::new(false) };
    /// The close button of the code was pressed.
    static CANCELLED: Cell<bool> = const { Cell::new(false) };
}

/// What the note the app shows means for an open session.
enum Note {
    /// It can take a photo now.
    Open(Option<String>),
    /// It is still there under something else, such as the diagram editor.
    Covered(Option<String>),
    Gone,
}

impl State {
    unsafe fn phone_note(&self) -> Note {
        if !self.can_draw() || !self.text.isEditable() {
            return Note::Gone;
        }
        let id = self.document.as_ref().map(|d| strv(d, "id"));
        if self.diagram.is_some() {
            Note::Covered(id)
        } else {
            Note::Open(id)
        }
    }
}

/// The writer is leaving the note. Called with the app state borrowed, so
/// the session is ended by the next `tick`.
pub fn note_left() {
    NOTE_LEFT.with(|left| left.set(true));
}

fn say(message: &str) {
    let _ = try_with_state_mut(|s| unsafe { s.set_status(message) });
}

extern "C" fn on_event(_context: *mut std::ffi::c_void) {
    tick();
}

/// The menu item: start a session for this note, or end the one that is open.
pub fn toggle() {
    if SESSION.with(|session| session.borrow().is_some()) {
        close();
        say("휴대폰 촬영을 끝냈어요");
        return;
    }
    let note = try_with_state_mut(|s| unsafe {
        match s.phone_note() {
            Note::Open(id) => Some((s.text.clone(), id)),
            _ => None,
        }
    });
    let Ok(Some(Some((text, document)))) = note else {
        say("노트를 연 뒤 다시 시도해 주세요");
        return;
    };
    let child = Command::new(core_exe())
        .arg("--phone-link")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        say("휴대폰 촬영을 시작하지 못했어요");
        return;
    };
    let input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (sender, events) = mpsc::channel();
    std::thread::spawn(move || {
        let wake = || unsafe {
            dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), on_event);
        };
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
            if sender.send(event).is_err() {
                return;
            }
            wake();
        }
        let _ = sender.send(json!({"event":"closed","reason":"ended"}));
        wake();
    });
    let anchor = {
        let visible = text.visibleRect();
        let point = text
            .window()
            .map(|window| text.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None))
            .filter(|point| NSPointInRect(*point, visible))
            .unwrap_or(NSPoint::new(visible.origin.x + visible.size.width / 2.0, visible.origin.y + visible.size.height / 2.0));
        NSRect::new(point, NSSize::new(1.0, 1.0))
    };
    NOTE_LEFT.with(|left| left.set(false));
    CANCELLED.with(|cancelled| cancelled.set(false));
    SESSION.with(|session| {
        *session.borrow_mut() = Some(Session {
            child,
            input,
            events,
            text,
            document,
            anchor,
            waiting: VecDeque::new(),
            panel: None,
            closer: None,
            connected: false,
        });
    });
    editor::set_phone_photo_active(true);
    say("휴대폰 연결을 준비하고 있어요");
}

/// End the session, if there is one. The helper stops when its input closes
/// and removes the photos it still holds.
pub fn close() {
    let Some(mut session) = SESSION.with(|session| session.try_borrow_mut().ok().and_then(|mut s| s.take())) else {
        return;
    };
    editor::set_phone_photo_active(false);
    session.hide_code();
    let _ = writeln!(session.input, r#"{{"op":"close"}}"#);
    let Session { input, mut child, .. } = session;
    drop(input);
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// Take what the helper has said and put waiting photos into the note. Runs
/// on the main thread with the app state free: from the app's timer, and as
/// soon as the helper says something.
pub fn tick() {
    let Ok(Some(note)) = try_with_state_mut(|s| unsafe { s.phone_note() }) else {
        return;
    };
    let mut status: Option<String> = None;
    let mut end: Option<String> = None;
    let mut open = false;
    let active = SESSION.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else { return false };
        let Some(session) = guard.as_mut() else { return false };
        while let Ok(event) = session.events.try_recv() {
            match event["event"].as_str() {
                Some("ready") => unsafe { session.show_code(event["url"].as_str().unwrap_or("")) },
                Some("connected") => {
                    session.connected = true;
                    session.hide_code();
                    status = Some("휴대폰이 연결됐어요 · 촬영한 사진이 이 노트에 들어갑니다".into());
                }
                Some("image") => {
                    if let (Some(id), Some(path)) = (event["id"].as_u64(), event["path"].as_str()) {
                        session.waiting.push_back((id, PathBuf::from(path)));
                    }
                }
                Some("closed") => {
                    end = Some(if event["reason"] == "idle" {
                        "오래 쓰지 않아 휴대폰 촬영을 끝냈어요".into()
                    } else {
                        "휴대폰 연결이 끊겼어요".into()
                    });
                }
                _ if event["ok"] == false => {
                    end = Some(format!(
                        "휴대폰 촬영을 시작하지 못했어요 · {}",
                        event["error"].as_str().unwrap_or("연결을 준비하지 못했습니다")
                    ));
                }
                _ => {}
            }
        }
        let current = match &note {
            Note::Gone => None,
            Note::Open(id) | Note::Covered(id) => Some(id.clone()),
        };
        match current {
            // A blank note became a kept one under the writer's hands.
            Some(Some(id)) if session.document.is_none() => session.document = Some(id),
            Some(id) if id == session.document => {}
            _ => end = end.take().or(Some("노트를 벗어나 휴대폰 촬영을 끝냈어요".into())),
        }
        if NOTE_LEFT.with(|left| left.replace(false)) {
            end = end.take().or(Some("노트를 벗어나 휴대폰 촬영을 끝냈어요".into()));
        }
        if let Some((_, hint, shown)) = &session.panel {
            if shown.elapsed() > HINT_AFTER {
                hint.setStringValue(&NSString::from_str(
                    "열리지 않으면 휴대폰이 Mac과 같은 Wi-Fi인지 확인해 주세요. 학교·카페 Wi-Fi에서는 휴대폰 핫스팟에 Mac을 연결하면 됩니다.",
                ));
            }
        }
        if CANCELLED.with(|cancelled| cancelled.replace(false)) {
            end = end.take().or(Some("휴대폰 촬영을 취소했어요".into()));
        }
        open = matches!(note, Note::Open(_));
        true
    });
    if !active {
        NOTE_LEFT.with(|left| left.set(false));
        return;
    }
    #[allow(clippy::never_loop)]
    while end.is_none() && open {
        let Some((id, path, text)) = SESSION.with(|cell| {
            let guard = cell.try_borrow().ok()?;
            let session = guard.as_ref()?;
            let (id, path) = session.waiting.front()?.clone();
            Some((id, path, session.text.clone()))
        }) else {
            break;
        };
        let result = match std::fs::read(&path) {
            Ok(bytes) => match unsafe { editor::insert_phone_picture(&text, &bytes) } {
                Some(result) => result,
                // A syllable is being composed. The photo goes in when it is written.
                None => break,
            },
            Err(_) => Err("사진을 읽지 못했습니다".to_owned()),
        };
        let _ = std::fs::remove_file(&path);
        SESSION.with(|cell| {
            if let Some(session) = cell.borrow_mut().as_mut() {
                session.waiting.pop_front();
                let answer = match &result {
                    Ok(()) => json!({"op":"ack","id":id,"ok":true}),
                    Err(error) => json!({"op":"ack","id":id,"ok":false,"error":error}),
                };
                if writeln!(session.input, "{answer}").and_then(|_| session.input.flush()).is_err() {
                    end = Some("휴대폰 연결이 끊겼어요".into());
                }
            }
        });
        status = Some(match result {
            Ok(()) => "휴대폰 사진을 노트에 넣었어요".into(),
            Err(error) => format!("휴대폰 사진을 넣지 못했어요 · {error}"),
        });
        // One photo a turn of the run loop: each is an undo step of its own.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), on_event) };
        break;
    }
    if let Some(message) = end {
        let started = SESSION.with(|cell| cell.try_borrow().ok().is_some_and(|s| s.as_ref().is_some_and(|s| s.connected || s.panel.is_some())));
        close();
        // Nothing has been shown yet: the status line alone reads as a menu item that did nothing.
        if !started {
            if let Some(mtm) = MainThreadMarker::new() {
                let alert = NSAlert::new(mtm);
                alert.setMessageText(&NSString::from_str("휴대폰 촬영을 시작하지 못했어요"));
                alert.setInformativeText(&NSString::from_str(message.rsplit(" · ").next().unwrap_or(&message)));
                alert.runModal();
            }
        }
        status = Some(message);
    }
    if let Some(message) = status {
        say(&message);
    }
}

impl Session {
    /// The code a phone's camera reads, in one of the app's glass panels
    /// beside where the menu was opened. It stays until a phone opens the
    /// page; its close button ends the session.
    unsafe fn show_code(&mut self, url: &str) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some((side, modules)) = code_modules(url) else { return };
        let Some(root) = self.text.window().and_then(|window| window.contentView()) else { return };
        // Beside the caret's place, inside the window.
        let at = root.convertRect_fromView(self.anchor, Some(&self.text)).origin;
        let bounds = root.bounds();
        let fit = |wanted: f64, low: f64, room: f64| wanted.max(low + 16.0).min((low + room - 16.0).max(low + 16.0));
        let origin = NSPoint::new(
            fit(at.x + 18.0, bounds.origin.x, bounds.size.width - PANEL_SIZE.width),
            fit(at.y - PANEL_SIZE.height / 2.0, bounds.origin.y, bounds.size.height - PANEL_SIZE.height),
        );
        let (shell, content) = theme::panel(NSRect::new(origin, PANEL_SIZE));
        let (width, height) = (PANEL_SIZE.width, PANEL_SIZE.height);

        if let Some(icon) = theme::icon_view("phone", rect(18., height - 40., 18., 18.)) {
            icon.setContentTintColor(Some(&theme::soft_selection_icon()));
            content.addSubview(&icon);
        }
        let title = text_label("휴대폰으로 사진 촬영", rect(42., height - 42., width - 90., 22.), 14., true);
        title.setTextColor(Some(&theme::ink_primary()));
        content.addSubview(&title);
        let closer = Closer::new(mtm);
        let close = theme::hover_glass_button(rect(width - 42., height - 46., 30., 30.));
        let label = NSString::from_str("휴대폰 촬영 닫기");
        close.setBordered(false);
        close.setTitle(&NSString::new());
        close.setImage(NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("xmark"), Some(&label)).as_deref());
        close.setImagePosition(NSCellImagePosition::ImageOnly);
        close.setContentTintColor(Some(&theme::ink_secondary()));
        close.setAccessibilityLabel(Some(&label));
        close.setTarget(Some(&closer));
        close.setAction(Some(sel!(closePhoneCode:)));
        content.addSubview(&close);
        content.addSubview(&theme::soft_divider(rect(16., height - 54., width - 32., 2.), true));

        let card = CODE_SIDE + 24.0;
        let code = CodeView::new(mtm, side, modules);
        code.setFrame(rect((width - card) / 2.0, height - 70.0 - card, card, card));
        content.addSubview(&code);

        let lead = text_label("휴대폰 카메라로 QR을 찍어 주세요", rect(16., height - 104.0 - card, width - 32., 20.), 13., true);
        lead.setTextColor(Some(&theme::ink_primary()));
        lead.setAlignment(NSTextAlignment::Center);
        content.addSubview(&lead);
        let hint = NSTextField::wrappingLabelWithString(
            &NSString::from_str("촬영한 사진이 쓰고 있는 줄 아래에 들어갑니다. 휴대폰이 Mac과 같은 Wi-Fi에 있어야 합니다."),
            mtm,
        );
        hint.setFont(Some(&font::regular(12.0)));
        hint.setTextColor(Some(&theme::ink_secondary()));
        hint.setAlignment(NSTextAlignment::Center);
        hint.setFrame(rect(18., 14., width - 36., height - 122.0 - card));
        content.addSubview(&hint);

        root.addSubview(&shell);
        self.panel = Some((shell, hint, Instant::now()));
        self.closer = Some(closer);
    }

    fn hide_code(&mut self) {
        if let Some((panel, ..)) = self.panel.take() {
            panel.removeFromSuperview();
        }
        self.closer = None;
    }
}

define_class!(
    #[unsafe(super = NSObject)]
    #[name = "StologyPhoneCodeCloser"]
    #[thread_kind = MainThreadOnly]
    struct Closer;
    impl Closer {
        /// The button sits in the app's event handling: the session ends in a turn of its own.
        #[unsafe(method(closePhoneCode:))]
        fn close_code(&self, _sender: Option<&AnyObject>) {
            CANCELLED.with(|cancelled| cancelled.set(true));
            unsafe { dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), on_event) };
        }
    }
);

impl Closer {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// The modules of a QR code for `text`, row by row from the top, without the
/// quiet zone: the side and whether each module is dark.
fn code_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    unsafe {
        let filter: Option<Retained<AnyObject>> =
            msg_send![objc2::class!(CIFilter), filterWithName: &*NSString::from_str("CIQRCodeGenerator")];
        let filter = filter?;
        let message = NSData::with_bytes(text.as_bytes());
        let _: () = msg_send![&*filter, setValue: &*message, forKey: &*NSString::from_str("inputMessage")];
        let _: () = msg_send![&*filter, setValue: &*NSString::from_str("M"), forKey: &*NSString::from_str("inputCorrectionLevel")];
        let image: Option<Retained<AnyObject>> = msg_send![&*filter, outputImage];
        let bitmap: Option<Retained<NSBitmapImageRep>> =
            msg_send![NSBitmapImageRep::alloc(), initWithCIImage: &*image?];
        let bitmap = bitmap?;
        let (width, height) = (bitmap.pixelsWide() as usize, bitmap.pixelsHigh() as usize);
        let (row, step) = (bitmap.bytesPerRow() as usize, bitmap.bitsPerPixel() as usize / 8);
        let data = bitmap.bitmapData();
        if data.is_null() || width == 0 || height == 0 || step == 0 {
            return None;
        }
        // The second byte is a colour sample whether alpha comes first or last.
        let sample = usize::from(step >= 3);
        let dark = |x: usize, y: usize| *data.add(y * row + x * step + sample) < 128;
        let filled: Vec<(usize, usize)> =
            (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).filter(|&(x, y)| dark(x, y)).collect();
        let left = filled.iter().map(|p| p.0).min()?;
        let top = filled.iter().map(|p| p.1).min()?;
        let side = filled.iter().map(|p| p.0).max()? - left + 1;
        if filled.iter().map(|p| p.1).max()? - top + 1 != side {
            return None;
        }
        let modules = (0..side * side).map(|i| dark(left + i % side, top + i / side)).collect();
        Some((side, modules))
    }
}

struct CodeModules {
    side: usize,
    dark: Vec<bool>,
}

define_class!(
    #[unsafe(super = NSView)]
    #[name = "StologyPhoneCode"]
    #[thread_kind = MainThreadOnly]
    #[ivars = CodeModules]
    struct CodeView;
    impl CodeView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }
        // Dark on white in every theme: that is what a camera reads. The
        // ink and the edge of the card are the theme's.
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            let card = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(NSInsetRect(bounds, 0.5, 0.5), 14.0, 14.0);
            NSColor::whiteColor().setFill();
            card.fill();
            theme::card_border().setStroke();
            card.setLineWidth(1.0);
            card.stroke();
            let code = self.ivars();
            // Four modules of quiet zone on every side.
            let module = (bounds.size.width.min(bounds.size.height) / (code.side + 8) as f64).floor().max(1.0);
            let origin = NSPoint::new(
                ((bounds.size.width - module * code.side as f64) / 2.0).round(),
                ((bounds.size.height - module * code.side as f64) / 2.0).round(),
            );
            theme::ink_primary().setFill();
            for (index, _) in code.dark.iter().enumerate().filter(|(_, dark)| **dark) {
                NSRectFill(NSRect::new(
                    NSPoint::new(origin.x + (index % code.side) as f64 * module, origin.y + (index / code.side) as f64 * module),
                    NSSize::new(module, module),
                ));
            }
        }
    }
);

impl CodeView {
    fn new(mtm: MainThreadMarker, side: usize, dark: Vec<bool>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(CodeModules { side, dark });
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_is_a_qr_symbol_the_right_way_up() {
        let (side, dark) = code_modules("http://192.168.0.12:51234/0123456789abcdef0123456789abcdef").unwrap();
        assert!(side >= 21 && (side - 17) % 4 == 0, "side {side}");
        let at = |x: usize, y: usize| dark[y * side + x];
        // A finder pattern in three corners, and none in the bottom right.
        for (x, y) in [(0, 0), (side - 7, 0), (0, side - 7)] {
            for i in 0..7 {
                assert!(at(x + i, y) && at(x + i, y + 6) && at(x, y + i) && at(x + 6, y + i));
            }
            for i in 1..6 {
                assert!(!at(x + i, y + 1) && !at(x + i, y + 5) && !at(x + 1, y + i) && !at(x + 5, y + i));
            }
            assert!(at(x + 3, y + 3));
        }
        let corner = (0..7).all(|i| at(side - 7 + i, side - 7) && at(side - 7, side - 7 + i));
        assert!(!corner);
    }
}
