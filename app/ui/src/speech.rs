use objc2_app_kit::{NSMenu, NSView};
use std::ffi::c_void;

extern "C" {
    fn STSpeechAddMenu(menu: *const c_void);
    fn STSpeechAddSettings(parent: *const c_void);
    pub fn STSpeechCloseSettings();
}

pub unsafe fn add_menu(menu: &NSMenu) {
    STSpeechAddMenu((menu as *const NSMenu).cast());
}

pub unsafe fn add_settings(parent: &NSView) {
    STSpeechAddSettings((parent as *const NSView).cast());
}
