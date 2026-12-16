//! Selects several rows of the native materials tree and runs its context menu.
//! Proves: the menu for gathered rows offers 말로 설명하기 and 삭제, and 삭제 asks
//! for exactly the picked files, without folders or missing originals.
//! Does not prove: the confirmation dialog or the move to the Trash in the app.
//! cargo run --locked --manifest-path app/ui/Cargo.toml --example tree-selection-smoke
#![allow(dead_code)]
#[path = "../src/document_tree.rs"]
mod document_tree;
#[path = "../src/font.rs"]
mod font;
#[path = "../src/menu_icons.rs"]
mod menu_icons;
#[path = "../src/scrollbar.rs"]
mod scrollbar;
#[path = "../src/theme.rs"]
mod theme;
use document_tree::Event;
use objc2::{rc::Retained, MainThreadMarker};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Value};
use std::collections::HashSet;

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("main thread")
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
fn strv(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_owned()
}
unsafe fn pick(outline: &NSOutlineView, keys: &[&str]) {
    let rows = NSMutableIndexSet::new();
    for row in 0..outline.numberOfRows() {
        let item = outline.itemAtRow(row).unwrap();
        let key: Retained<NSString> = Retained::cast_unchecked(item);
        if keys.contains(&key.to_string().as_str()) { rows.addIndex(row as usize); }
    }
    assert_eq!(rows.count(), keys.len(), "every key has a visible row");
    outline.selectRowIndexes_byExtendingSelection(&rows, false);
}
fn main() {
    unsafe {
        let _app = NSApplication::sharedApplication(mtm());
        let doc = |id: &str, path: &str, missing: bool| json!({"id":id,"workspace_id":"w","title":id,"path":path,"kind":"md","version":1,"missing":missing});
        let tree = json!({"folders":[{"path":"1주차"}],"entries":[
            doc("inside", "1주차/inside.md", false), doc("a", "a.md", false),
            doc("b", "b.md", false), doc("gone", "gone.md", true)]});
        let (scroll, controller) = document_tree::build(&tree, Some("b"), &HashSet::new(), &Default::default(), rect(0., 0., 280., 400.));
        let outline: Retained<NSOutlineView> = Retained::cast_unchecked(scroll.documentView().unwrap());
        let menu = NSMenu::new(mtm());
        menu.setAutoenablesItems(false);
        let titles = |menu: &NSMenu| menu.itemArray().iter().filter(|i| !i.isSeparatorItem()).map(|i| i.title().to_string()).collect::<Vec<_>>();

        // A picked folder adds its files to the interview but never to the deletion.
        pick(&outline, &["folder:1주차", "doc:a", "doc:b", "doc:gone"]);
        controller.populate_selection_menu(&menu);
        assert!(document_tree::drain().is_empty(), "gathering rows opens nothing");
        let shown = titles(&menu);
        println!("{shown:?}");
        assert_eq!(shown.len(), 2);
        assert!(shown[0].ends_with("말로 설명하기 (3개)") && shown[1].ends_with("삭제 (2개)"));

        // The menu keeps the files it was built for even if the selection changes.
        controller.select_document(Some("b"));
        menu.performActionForItemAtIndex(menu.numberOfItems() - 1);
        let events = document_tree::drain();
        let [Event::DeleteMany(docs)] = events.as_slice() else { panic!("{events:?}") };
        assert_eq!(docs.iter().map(|d| strv(d, "id")).collect::<Vec<_>>(), ["a", "b"]);

        // Nothing to delete: the item is left out.
        pick(&outline, &["folder:1주차", "doc:gone"]);
        controller.populate_selection_menu(&menu);
        assert_eq!(titles(&menu).len(), 1);
        println!("tree-selection-smoke: passed");
    }
}
