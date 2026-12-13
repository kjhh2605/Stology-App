//! macOS 27 no longer draws `NSMenuItem.image` in context menus, so an item's
//! icon is moved into the start of its title as a text attachment.
use objc2::rc::Retained;
use objc2::{msg_send, AnyThread};
use objc2_app_kit::*;
use objc2_foundation::*;

/// Every icon sits in a box this wide, so titles start in one column.
const BOX: f64 = 18.;
const GAP: &str = "\u{2002}";

/// Move each item's image (and those of its submenus) into its title.
/// Items without an image get an empty box when any sibling has one.
pub unsafe fn inline(menu: &NSMenu) {
    let items = menu.itemArray();
    let any = items.iter().any(|i| i.image().is_some());
    for item in items.iter() {
        if let Some(sub) = item.submenu() {
            inline(&sub);
        }
        if item.isSeparatorItem() || !any {
            continue;
        }
        let image = item.image();
        let plain = item.title();
        let title = match item.attributedTitle() {
            Some(t) => NSMutableAttributedString::initWithAttributedString(NSMutableAttributedString::alloc(), &t),
            None => NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &plain),
        };
        let font = NSFont::menuFontOfSize(0.);
        let full = NSRange::new(0, title.length());
        if item.attributedTitle().is_none() {
            title.addAttribute_value_range(NSFontAttributeName, &font, full);
        }
        let attachment = NSTextAttachment::new();
        let boxed = boxed(image.as_deref(), &font);
        attachment.setBounds(NSRect::new(
            NSPoint::new(0., ((font.capHeight() - boxed.size().height) / 2.).round()),
            boxed.size(),
        ));
        attachment.setImage(Some(&boxed));
        let icon: Retained<NSAttributedString> =
            msg_send![objc2::class!(NSAttributedString), attributedStringWithAttachment: &*attachment];
        let head = NSMutableAttributedString::initWithAttributedString(NSMutableAttributedString::alloc(), &icon);
        head.appendAttributedString(&NSAttributedString::from_nsstring(&NSString::from_str(GAP)));
        head.addAttribute_value_range(NSFontAttributeName, &font, NSRange::new(0, head.length()));
        title.insertAttributedString_atIndex(&head, 0);
        item.setImage(None);
        item.setAttributedTitle(Some(&title));
        let _: () = msg_send![&*item, setAccessibilityLabel: &*plain];
    }
}

/// The icon centred in a fixed box; an empty box when there is none.
unsafe fn boxed(image: Option<&NSImage>, font: &NSFont) -> Retained<NSImage> {
    let height = (font.pointSize() + 3.).round();
    let size = NSSize::new(BOX, height);
    let canvas = NSImage::initWithSize(NSImage::alloc(), size);
    let Some(image) = image else { return canvas };
    let mut inner = image.size();
    if inner.height > height {
        inner = NSSize::new(inner.width * height / inner.height, height);
    }
    if inner.width > BOX {
        inner = NSSize::new(BOX, inner.height * BOX / inner.width);
    }
    let rect = NSRect::new(
        NSPoint::new(((BOX - inner.width) / 2.).round(), ((height - inner.height) / 2.).round()),
        inner,
    );
    #[allow(deprecated)]
    canvas.lockFocus();
    image.drawInRect_fromRect_operation_fraction(rect, NSRect::ZERO, NSCompositingOperation::SourceOver, 1.);
    #[allow(deprecated)]
    canvas.unlockFocus();
    canvas.setTemplate(image.isTemplate());
    canvas
}
