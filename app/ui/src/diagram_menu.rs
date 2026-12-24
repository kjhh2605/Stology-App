//! Shared context menu and focused canvas shortcuts.
use super::*;
use Action::*;

const COMMANDS: &[(Action, &str)] = &[
    (Cut, "잘라내기"),
    (Copy, "복사"),
    (Paste, "붙여넣기"),
    (Duplicate, "복제"),
    (All, "모두 선택"),
    (Front, "맨 앞으로 가져오기"),
    (Forward, "한 단계 앞으로"),
    (Backward, "한 단계 뒤로"),
    (Back, "맨 뒤로 보내기"),
    (Group, "그룹화"),
    (Ungroup, "그룹 해제"),
    (Frame, "영역 프레임 만들기"),
    (Lock, "잠금"),
    (Unlock, "잠금 해제"),
    (Left, "왼쪽"),
    (Center, "가로 가운데"),
    (Right, "오른쪽"),
    (Top, "위쪽"),
    (Middle, "세로 가운데"),
    (Bottom, "아래쪽"),
    (Horizontal, "가로 간격 동일하게"),
    (Vertical, "세로 간격 동일하게"),
    (Width, "너비"),
    (Height, "높이"),
    (Size, "너비와 높이"),
    (CopyStyle, "스타일 복사"),
    (PasteStyle, "스타일 붙여넣기"),
    (Fit, "전체 그림에 맞추기"),
    (FitSelection, "선택 영역에 맞추기"),
    (Delete, "삭제"),
    (Edit, "글자 편집"),
];

impl Surface {
    pub(super) unsafe fn context_menu(&self, p: Point) -> Retained<NSMenu> {
        let mut m = self.ivars().model.borrow_mut();
        let hit = m
            .hits(p, false)
            .find(|i| m.selected.contains(i))
            .or_else(|| m.hit(p, false));
        if let Some(i) = hit {
            if !m.selected.contains(&i) {
                m.select_item(i, false);
            }
        } else {
            m.selected.clear();
        }
        drop(m);
        self.refresh();
        let m = self.ivars().model.borrow();
        let menu = NSMenu::new(mtm());
        menu.setAllowsContextMenuPlugIns(false);
        menu.setAutoenablesItems(false);
        let add = |target: &NSMenu, action: Action| {
            let tag = COMMANDS.iter().position(|&(a, _)| a == action).unwrap();
            let item = self.menu_item(target, COMMANDS[tag].1, sel!(diagramAction:), tag as _);
            item.setEnabled(
                m.enabled(action)
                    && (action != PasteStyle || self.ivars().style.borrow().is_some()),
            );
            if let Some((_, _, key, shift)) = KEYS.iter().find(|&&(a, _, _, _)| a == action) {
                item.setKeyEquivalent(&NSString::from_str(key));
                let mut flags = NSEventModifierFlags::Command;
                if *shift {
                    flags |= NSEventModifierFlags::Shift;
                }
                item.setKeyEquivalentModifierMask(flags);
            }
        };
        let section = |actions: &[Action]| {
            if menu.numberOfItems() > 0 {
                menu.addItem(&NSMenuItem::separatorItem(mtm()));
            }
            for &a in actions {
                add(&menu, a);
            }
        };
        if let Some(i) = hit {
            if m.has_locked() {
                section(&[Unlock, Copy, FitSelection]);
            } else {
                if m.document.0[i].kind == Kind::Arrow {
                    self.arrow_items(&menu, &m.document.0[i]);
                }
                if m.enabled(Edit) {
                    section(&[Edit]);
                }
                section(&[Cut, Copy, Paste, Duplicate]);
                section(&[Front, Forward, Backward, Back]);
                if m.selected.len() > 1 {
                    for (name, actions) in [
                        ("정렬", &[Left, Center, Right, Top, Middle, Bottom][..]),
                        ("간격 분배", &[Horizontal, Vertical][..]),
                        ("크기 맞추기", &[Width, Height, Size][..]),
                    ] {
                        let sub = NSMenu::new(mtm());
                        sub.setAutoenablesItems(false);
                        for &a in actions {
                            add(&sub, a);
                        }
                        let item = NSMenuItem::new(mtm());
                        item.setTitle(&NSString::from_str(name));
                        item.setSubmenu(Some(&sub));
                        item.setEnabled(actions.iter().any(|&a| m.enabled(a)));
                        menu.addItem(&item);
                    }
                }
                section(&[Group, Ungroup, Frame, Lock]);
                section(&[CopyStyle, PasteStyle]);
                section(&[FitSelection, Fit]);
                section(&[Delete]);
            }
        } else {
            section(&[Paste, All, Fit]);
        }
        editor::menu_icons::inline(&menu);
        menu
    }
    pub(super) fn menu_action(&self, tag: isize) {
        if let Some(&(a, _)) = COMMANDS.get(tag as usize) {
            self.perform_action(a);
        }
    }
    pub(super) fn perform_action(&self, a: Action) {
        let state = self.ivars();
        if state.field.borrow().is_some() {
            return;
        }
        {
            let m = state.model.borrow();
            if m.drag.is_some() || m.marquee.is_some() || !m.enabled(a) {
                return;
            }
        }
        match a {
            Copy => {
                self.copy_selection();
            }
            Cut => {
                if self.copy_selection() {
                    state.model.borrow_mut().arrange(Cut, None);
                }
            }
            Paste => self.paste_selection(),
            Edit => unsafe { self.edit_text() },
            CopyStyle => {
                let m = state.model.borrow();
                *state.style.borrow_mut() = Some(m.document.0[m.selected[0]].clone());
            }
            Fit | FitSelection => {
                if let Some(scroll) = self.enclosingScrollView() {
                    let m = state.model.borrow();
                    let mut bounds = NSRect::ZERO;
                    for (i, e) in m.document.0.iter().enumerate() {
                        if a == Fit || m.selected.contains(&i) {
                            bounds = NSUnionRect(bounds, unsafe { element_bounds(e, &m.document) });
                        }
                    }
                    drop(m);
                    scroll.magnifyToFitRect(NSInsetRect(bounds, -24., -24.));
                }
            }
            _ => state
                .model
                .borrow_mut()
                .arrange(a, state.style.borrow().as_ref()),
        }
        self.refresh();
    }
    pub(super) fn object_shortcut(&self, event: &NSEvent) -> bool {
        let flags = event.modifierFlags();
        if !flags.contains(NSEventModifierFlags::Command)
            || flags.intersects(NSEventModifierFlags::Control | NSEventModifierFlags::Option)
            || self.ivars().field.borrow().is_some()
            || !self
                .window()
                .and_then(|w| w.firstResponder())
                .is_some_and(|r| std::ptr::eq(&*r, (self as *const Self).cast()))
        {
            return false;
        }
        let shift = flags.contains(NSEventModifierFlags::Shift);
        if let Some(&(a, ..)) = KEYS
            .iter()
            .find(|&&(_, code, _, s)| code == event.keyCode() && shift == s)
        {
            self.perform_action(a);
            return true;
        }
        false
    }
}
const KEYS: &[(Action, u16, &str, bool)] = &[
    (All, 0, "a", false),
    (Duplicate, 2, "d", false),
    (Cut, 7, "x", false),
    (Copy, 8, "c", false),
    (Paste, 9, "v", false),
    (Group, 5, "g", false),
    (Ungroup, 5, "g", true),
    (Lock, 37, "l", false),
    (Unlock, 37, "l", true),
    (Front, 30, "]", true),
    (Forward, 30, "]", false),
    (Backward, 33, "[", false),
    (Back, 33, "[", true),
];
