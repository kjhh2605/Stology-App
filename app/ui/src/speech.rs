use objc2_app_kit::{NSMenu, NSTextView, NSView};
use std::ffi::{c_char, c_int, c_void, CStr};

extern "C" {
    fn STSpeechAddMenu(menu: *const c_void);
    fn STSpeechAddSettings(parent: *const c_void);
    pub fn STSpeechCloseSettings();
    fn STSpeechTakeDelivery(view: *const c_void, seconds: *mut f64, pauses: *mut c_int, text: *mut *mut c_char) -> c_int;
}

pub unsafe fn add_menu(menu: &NSMenu) {
    STSpeechAddMenu((menu as *const NSMenu).cast());
}

pub unsafe fn add_settings(parent: &NSView) {
    STSpeechAddSettings((parent as *const NSView).cast());
}

/// A ⌘E transcript the dictation just placed in a text view.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    pub text: String,
    /// From the first to the last voiced moment of the recording.
    pub seconds: f64,
    /// Silences of 2 s or more inside that span.
    pub pauses: u32,
}

/// The transcript dictation placed in `view` since the last call, taken once.
pub unsafe fn take_delivery(view: &NSTextView) -> Option<Delivery> {
    let (mut seconds, mut pauses, mut text) = (0f64, 0 as c_int, std::ptr::null_mut::<c_char>());
    if STSpeechTakeDelivery((view as *const NSTextView).cast(), &mut seconds, &mut pauses, &mut text) == 0 || text.is_null() {
        return None;
    }
    let owned = CStr::from_ptr(text).to_string_lossy().into_owned();
    libc::free(text.cast());
    Some(Delivery { text: owned, seconds, pauses: pauses.max(0) as u32 })
}
