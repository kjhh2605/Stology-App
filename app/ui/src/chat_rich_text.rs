//! Local, read-only presentation. Stored/copyable answers remain Markdown.
use super::*;
use pulldown_cmark::{html, CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd, TextMergeStream};
#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

pub fn content(source: &str) -> String {
    let mut diagram = false;
    let mut anchor = false;
    let parser = Parser::new_ext(source, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS);
    let events = link_bare_urls(TextMergeStream::new(parser)).into_iter().map(|e| match e {
        // Model HTML is text, never executable markup. Remote images are alt text.
        Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
        Event::Start(Tag::Image { .. }) => Event::Html("<span class=\"image-alt\">".into()),
        Event::End(TagEnd::Image) => Event::Html("</span>".into()),
        // 웹 주소만 누를 수 있는 링크가 된다. 메일 주소를 비롯한 그 밖의 주소는 글자로만 남는다.
        Event::Start(Tag::Link { link_type, dest_url, .. }) => {
            anchor = web_link(&dest_url);
            let mut address = String::new();
            html::push_html(&mut address, [Event::Text(dest_url)].into_iter());
            let open = if anchor { format!("<a class=\"link\" href=\"{}\">", address.replace('"', "&quot;")) } else { "<span class=\"link\">".to_owned() };
            // 주소가 곧 글자인 링크는 주소를 한 번만 보인다.
            let shown = if matches!(link_type, LinkType::Autolink | LinkType::Email) { String::new() } else { format!("{address} · ") };
            Event::Html(format!("{open}{shown}").into())
        }
        Event::End(TagEnd::Link) => Event::Html(if anchor { "</a>" } else { "</span>" }.into()),
        Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) if info.split_whitespace().next().is_some_and(|v| v.eq_ignore_ascii_case("mermaid")) => {
            diagram = true;
            Event::Html("<pre class=\"diagram-source\"><code>".into())
        }
        Event::End(TagEnd::CodeBlock) if diagram => {
            diagram = false;
            Event::Html("</code></pre>".into())
        }
        other => other,
    });
    let mut events = highlight_code_blocks(events);
    mark_wide_ordered_lists(&mut events);
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}
/// 펜스 코드 블록을 언어에 맞게 색칠한 HTML로 바꾼다. 언어가 없으면 내용으로 추정하고,
/// 모르는 언어와 일반 텍스트는 색 없이 둔다. 다이어그램 원문은 이미 바뀌어 지나간다.
fn highlight_code_blocks<'a>(events: impl Iterator<Item = Event<'a>>) -> Vec<Event<'a>> {
    let mut out = Vec::new();
    let mut block: Option<(String, String)> = None;
    for event in events {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => block = Some((info.into_string(), String::new())),
            Event::Text(text) if block.is_some() => block.as_mut().unwrap().1.push_str(&text),
            Event::End(TagEnd::CodeBlock) if block.is_some() => {
                let (info, code) = block.take().unwrap();
                out.push(Event::Html(code_block_html(&info, &code).into()));
            }
            other => out.push(other),
        }
    }
    // 스트리밍 중에는 닫히지 않은 블록이 없지만(파서가 문서 끝에서 닫는다) 혹시 남으면 글로 둔다.
    if let Some((info, code)) = block { out.push(Event::Html(code_block_html(&info, &code).into())); }
    out
}
fn code_block_html(info: &str, code: &str) -> String {
    use crate::editor::code_highlight::{canonical_language, effective_language, highlight_code, CODE_LANGUAGES};
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let language = if info.trim().is_empty() { effective_language(info, code) } else { canonical_language(info) };
    // 언어 이름은 블록 위에 고정해 두고, 가로로 긴 코드만 그 아래에서 스크롤한다.
    // 목록에 없는 언어는 답변에 적힌 이름을 그대로 보이고, 일반 텍스트는 이름을 달지 않는다.
    let (class, label) = if language == "text" {
        (String::new(), String::new())
    } else {
        let name = CODE_LANGUAGES.iter().find(|(id, _)| *id == language).map_or(language.as_str(), |(_, title)| *title);
        (format!(" class=\"language-{}\"", escape(&language)), format!("<div class=\"code-language\">{}</div>", escape(name)))
    };
    // 노트에 붙일 때 다시 쓰는 펜스 언어. 답변에 적힌 그대로다.
    let mut html = format!("<div class=\"code\" data-info=\"{}\">{label}<pre><code{class}>", escape(info.trim()));
    let mut at = 0;
    for span in highlight_code(info, code) {
        if span.bytes.start > at { html.push_str(&escape(&code[at..span.bytes.start])); }
        let [r, g, b] = span.rgb;
        html.push_str(&format!("<span style=\"color:#{r:02x}{g:02x}{b:02x}\">{}</span>", escape(&code[span.bytes.clone()])));
        at = span.bytes.end;
    }
    html.push_str(&escape(&code[at..]));
    html.push_str("</code></pre></div>\n");
    html
}
/// 글에 그대로 적힌 http(s) 주소의 범위. 한글 조사나 문장 부호가 바로 붙는 일이 많아
/// 주소는 ASCII 글자에서 끝나고, 끝의 문장 부호와 짝 없는 닫는 괄호는 뺀다.
fn bare_urls(text: &str) -> Vec<std::ops::Range<usize>> {
    crate::editor::bare_urls(text, true)
}
/// 글에 그대로 적힌 http(s) 주소를 `<주소>` 자동 링크와 같은 링크로 바꾼다.
/// 코드와 이미 링크·그림인 글은 그대로 둔다.
fn link_bare_urls<'a>(events: impl Iterator<Item = Event<'a>>) -> Vec<Event<'a>> {
    let mut out = Vec::new();
    let mut literal = 0usize;
    for event in events {
        match &event {
            Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. }) => literal += 1,
            Event::End(TagEnd::CodeBlock | TagEnd::Link | TagEnd::Image) => literal -= 1,
            Event::Text(text) if literal == 0 => {
                let urls = bare_urls(text);
                if !urls.is_empty() {
                    let mut at = 0;
                    for url in urls {
                        if url.start > at { out.push(Event::Text(text[at..url.start].to_owned().into())); }
                        let address: CowStr = text[url.clone()].to_owned().into();
                        out.push(Event::Start(Tag::Link { link_type: LinkType::Autolink, dest_url: address.clone(), title: "".into(), id: "".into() }));
                        out.push(Event::Text(address));
                        out.push(Event::End(TagEnd::Link));
                        at = url.end;
                    }
                    if at < text.len() { out.push(Event::Text(text[at..].to_owned().into())); }
                    continue;
                }
            }
            _ => {}
        }
        out.push(event);
    }
    out
}
/// 번호 표지는 목록 왼쪽 여백 안에 그려진다. 마지막 번호가 두 자리 이상인 목록만
/// 자릿수 클래스를 붙여 여백을 넓히고, 1~9번 목록은 기본 여백을 그대로 쓴다.
fn mark_wide_ordered_lists(events: &mut [Event]) {
    for i in 0..events.len() {
        let Event::Start(Tag::List(Some(start))) = events[i] else { continue };
        let (mut depth, mut items) = (0usize, 0u64);
        for e in &events[i + 1..] {
            match e {
                Event::Start(Tag::List(_)) => depth += 1,
                Event::End(TagEnd::List(_)) if depth == 0 => break,
                Event::End(TagEnd::List(_)) => depth -= 1,
                Event::Start(Tag::Item) if depth == 0 => items += 1,
                _ => {}
            }
        }
        let last = start.saturating_add(items.saturating_sub(1));
        let class = match last { 0..=9 => continue, 10..=99 => "digits-2", _ => "digits-3" };
        let start_attr = if start == 1 { String::new() } else { format!(" start=\"{start}\"") };
        events[i] = Event::Html(format!("<ol class=\"{class}\"{start_attr}>\n").into());
    }
}
fn theme_css_vars() -> String {
    let p = crate::theme::palette();
    format!(
        "--ink:{};--muted:{};--quote-border:{};--code-bg:{};--code-inline:{};--code-lang:{};--border:{};--th-bg:{};--accent:{};--accent-hover:{};--diagram-bg:{};--copy-ink:{};--copy-border:{};",
        p.css_ink,
        p.css_muted,
        p.css_quote_border,
        p.css_code_bg,
        p.css_code_inline_bg,
        p.css_code_lang,
        p.css_border,
        p.css_th_bg,
        p.css_accent,
        p.css_accent_hover,
        p.css_diagram_bg,
        p.css_copy_ink,
        p.css_copy_border,
    )
}
fn shell() -> String {
    format!(r#"<!doctype html><html lang="ko"><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-stology'; style-src 'unsafe-inline'; img-src data:; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none'"><style>
:root{{{}}}
html,body{{margin:0;padding:0;background:transparent;color:var(--ink);font:13px/1.65 -apple-system,BlinkMacSystemFont,sans-serif;overflow-wrap:anywhere}}
#answer{{display:flow-root}}p{{margin:0 0 10px}}h1,h2,h3,h4,h5,h6{{line-height:1.4;margin:16px 0 8px;font-weight:700}}h1{{font-size:20px}}h2{{font-size:17px}}h3{{font-size:15px}}h4,h5,h6{{font-size:13px}}#answer>:first-child{{margin-top:0}}#answer>:last-child{{margin-bottom:0}}
ul,ol{{padding-left:22px;margin:8px 0}}ol.digits-2{{padding-left:30px}}ol.digits-3{{padding-left:38px}}li{{margin:4px 0}}li>p{{margin:0}}blockquote{{border-left:3px solid var(--quote-border);margin:10px 0;padding:2px 10px;color:var(--muted)}}code{{font:12px/1.6 ui-monospace,monospace;background:var(--code-inline);padding:2px 4px;border-radius:4px}}pre{{background:var(--code-bg);border-radius:8px;padding:10px;overflow:auto;white-space:pre;margin:10px 0}}pre code{{padding:0;background:none}}.code{{background:var(--code-bg);border-radius:8px;margin:10px 0}}.code>pre{{margin:0;background:none}}.code-language{{font:600 11px/1 -apple-system,BlinkMacSystemFont,sans-serif;color:var(--code-lang);padding:9px 10px 0}}.code-language+pre{{padding-top:7px}}table{{border-collapse:collapse;font-size:12px;width:100%;margin:10px 0}}th,td{{border:1px solid var(--border);padding:6px;text-align:left;min-width:32px}}th{{background:var(--th-bg)}}hr{{border:0;border-top:1px solid var(--border);margin:14px 0}}.link{{color:var(--accent)}}.diagram{{overflow:auto;margin:10px 0;padding:8px;background:var(--diagram-bg);border-radius:8px}}.diagram svg{{max-width:100%;height:auto;display:block;margin:auto}}summary{{color:var(--muted);font-size:11px;cursor:pointer}}::-webkit-scrollbar{{width:15px;height:15px;background:transparent}}::-webkit-scrollbar-track,::-webkit-scrollbar-corner{{background:transparent}}::-webkit-scrollbar-thumb{{background:rgba(0,0,0,.26);background-clip:padding-box;border:3.375px solid transparent;border-radius:7.5px}}.notice{{font-size:11px;color:var(--muted)}}
a.link{{text-decoration:none;cursor:pointer}}a.link:hover{{text-decoration:underline}}
.code{{position:relative}}button.copy{{font:500 11px/1 -apple-system,BlinkMacSystemFont,sans-serif;color:var(--copy-ink);background:rgba(255,255,255,.78);border:1px solid var(--copy-border);border-radius:5px;padding:3px 7px;cursor:pointer;opacity:0;transition:opacity .12s}}button.copy:hover{{color:var(--accent-hover);background:#fff}}button.copy.done{{color:var(--accent);opacity:1}}.code>button.copy{{position:absolute;top:5px;right:6px}}.code:hover>button.copy,.diagram:hover button.copy{{opacity:1}}.diagram-actions{{float:right;display:flex;gap:4px;margin-top:8px}}.diagram>details{{margin-top:8px}}
</style></head><body><main id="answer"></main><script nonce="stology">{}</script><script nonce="stology">{}</script></body></html>"#,
        theme_css_vars(),
        include_str!("../../assets/chat/mermaid.min.js").replace("</script", "<\\/script"), include_str!("chat_rich_text.js"))
}
/// 답변에서 누르면 브라우저로 넘기는 주소. 노트의 `열기`와 달리 메일 주소는 열지 않는다.
fn web_link(address: &str) -> bool {
    crate::editor::written_as(address, &["https://", "http://"])
}
/// 답변 뷰가 받은 이동 요청의 처리. 뷰는 처음 싣는 자기 문서 말고는 어디로도
/// 이동하지 않고, 사용자가 누른 웹 링크만 기본 브라우저로 넘긴다.
#[derive(Debug, PartialEq)]
enum Navigation { Load, OpenInBrowser, Refuse }
fn navigation(link_clicked: bool, url: &str) -> Navigation {
    match link_clicked {
        true if web_link(url) => Navigation::OpenInBrowser,
        false if url == "about:blank" => Navigation::Load,
        _ => Navigation::Refuse,
    }
}
thread_local! {
    // WKWebView는 대리자를 약하게 잡는다. 상태가 없어 모든 답변 뷰가 하나를 같이 쓴다.
    static NAVIGATION: Retained<AnyObject> = unsafe {
        const LINK_ACTIVATED: isize = 0;
        const CANCEL: isize = 0;
        const ALLOW: isize = 1;
        extern "C" fn decide(_this: &AnyObject, _cmd: Sel, _web: &AnyObject, action: &AnyObject, handler: &block2::Block<dyn Fn(isize)>) {
            unsafe {
                let kind: isize = msg_send![action, navigationType];
                let request: Retained<AnyObject> = msg_send![action, request];
                let url: Option<Retained<NSURL>> = msg_send![&request, URL];
                let address = url.as_ref().and_then(|url| url.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
                let decision = navigation(kind == LINK_ACTIVATED, &address);
                handler.call((if decision == Navigation::Load { ALLOW } else { CANCEL },));
                if let Some(url) = url.filter(|_| decision == Navigation::OpenInBrowser) {
                    NSWorkspace::sharedWorkspace().openURL(&url);
                }
            }
        }
        let mut builder = objc2::runtime::ClassBuilder::new(c"StologyAnswerNavigation", NSObject::class()).expect("unique class");
        builder.add_method(sel!(webView:decidePolicyForNavigationAction:decisionHandler:), decide as extern "C" fn(_, _, _, _, _));
        msg_send![builder.register(), new]
    };
}
/// 답변 뷰의 복사 단추가 앱에 맡기는 일. 글은 그대로, 코드는 다른 앱에는 코드만,
/// 노트에는 코드 블록째로 붙고, 그림은 뷰 안의 영역이다.
#[derive(Debug, PartialEq)]
enum CopyRequest { Text(String), Code { info: String, code: String }, Image(NSRect) }
fn copy_request(message: &str) -> Option<CopyRequest> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    if let Some(code) = value["code"].as_str() {
        return Some(CopyRequest::Code { info: value["info"].as_str().unwrap_or("").to_owned(), code: code.to_owned() })
    }
    if let Some(text) = value["text"].as_str() { return Some(CopyRequest::Text(text.to_owned())) }
    let image = &value["image"];
    let [x, y, w, h] = ["x", "y", "width", "height"].map(|k| image[k].as_f64().filter(|v| v.is_finite()));
    let (x, y, w, h) = (x?, y?, w?, h?);
    (w >= 1. && h >= 1.).then(|| rect(x.max(0.), y.max(0.), w, h))
        .map(CopyRequest::Image)
}
/// 그림은 PNG와 TIFF로 함께 담아 노트와 다른 앱 어디에 붙여도 그림으로 들어가게 한다.
unsafe fn copy_image(image: &NSImage) {
    let Some(tiff) = image.TIFFRepresentation() else { return };
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    let rep: Option<Retained<AnyObject>> = msg_send![objc2::runtime::AnyClass::get(c"NSBitmapImageRep").unwrap(), imageRepWithData:&*tiff];
    if let Some(rep) = rep {
        const PNG: usize = 4;
        let png: Option<Retained<NSData>> = msg_send![&rep, representationUsingType:PNG properties:&*NSDictionary::<NSString, AnyObject>::new()];
        if let Some(png) = png { board.setData_forType(Some(&png), NSPasteboardTypePNG); }
    }
    board.setData_forType(Some(&tiff), NSPasteboardTypeTIFF);
}
thread_local! {
    // 답변 뷰의 `answerCopy` 메시지를 받는다. 상태가 없어 모든 답변 뷰가 하나를 같이 쓴다.
    static COPY: Retained<AnyObject> = unsafe {
        extern "C" fn receive(_this: &AnyObject, _cmd: Sel, _controller: &AnyObject, message: &AnyObject) {
            unsafe {
                let body: Option<Retained<AnyObject>> = msg_send![message, body];
                let Some(body) = body.and_then(|b| b.downcast::<NSString>().ok()) else { return };
                match copy_request(&body.to_string()) {
                    Some(CopyRequest::Text(text)) => {
                        let board = NSPasteboard::generalPasteboard();
                        board.clearContents();
                        board.setString_forType(&NSString::from_str(&text), NSPasteboardTypeString);
                    }
                    Some(CopyRequest::Code { info, code }) => {
                        let board = NSPasteboard::generalPasteboard();
                        board.clearContents();
                        board.setString_forType(&NSString::from_str(&code), NSPasteboardTypeString);
                        let block = crate::editor::fenced_code(&info, &code);
                        board.setString_forType(&NSString::from_str(&block), &NSString::from_str(crate::editor::NOTE_BLOCKS_TYPE));
                    }
                    Some(CopyRequest::Image(area)) => {
                        let web: Option<Retained<AnyObject>> = msg_send![message, webView];
                        let Some(web) = web else { return };
                        let config: Retained<AnyObject> = msg_send![objc2::runtime::AnyClass::get(c"WKSnapshotConfiguration").unwrap(), new];
                        let _: () = msg_send![&config, setRect: area];
                        let done = block2::RcBlock::new(|image: *mut NSImage, _error: *mut AnyObject| {
                            if let Some(image) = image.as_ref() { copy_image(image); }
                        });
                        let _: () = msg_send![&web, takeSnapshotWithConfiguration:&*config completionHandler:&*done];
                    }
                    None => {}
                }
            }
        }
        let mut builder = objc2::runtime::ClassBuilder::new(c"StologyAnswerCopy", NSObject::class()).expect("unique class");
        if let Some(protocol) = objc2::runtime::AnyProtocol::get(c"WKScriptMessageHandler") { builder.add_protocol(protocol); }
        builder.add_method(sel!(userContentController:didReceiveScriptMessage:), receive as extern "C" fn(_, _, _, _));
        msg_send![builder.register(), new]
    };
}
thread_local! {
    static DATA_STORE: Retained<AnyObject> = unsafe {
        let cls = objc2::runtime::AnyClass::get(c"WKWebsiteDataStore").unwrap();
        msg_send![cls, nonPersistentDataStore]
    };
}
/// WKWebView는 스크롤할 것이 없어도 휠 이벤트를 삼켜 대화 목록이 멈춘다.
/// 세로 휠은 바깥 스크롤 뷰로 넘기고, 가로 휠(넓은 표·코드)만 웹뷰가 처리한다.
fn wheel_web_view_class() -> &'static objc2::runtime::AnyClass {
    use objc2::runtime::{AnyClass, ClassBuilder};
    static CLASS: std::sync::OnceLock<&'static AnyClass> = std::sync::OnceLock::new();
    CLASS.get_or_init(|| unsafe {
        let parent = AnyClass::get(c"WKWebView").expect("system WebKit");
        let mut builder = ClassBuilder::new(c"StologyWheelWebView", parent).expect("unique class");
        extern "C" fn wheel(this: &AnyObject, _cmd: Sel, event: &NSEvent) {
            unsafe {
                if event.scrollingDeltaY().abs() >= event.scrollingDeltaX().abs() {
                    let next: Option<Retained<NSResponder>> = msg_send![this, nextResponder];
                    if let Some(next) = next {
                        let _: () = msg_send![&next, scrollWheel: event];
                        return;
                    }
                }
                let parent = AnyClass::get(c"WKWebView").expect("system WebKit");
                let _: () = msg_send![super(this, parent), scrollWheel: event];
            }
        }
        extern "C" fn will_open_menu(this: &AnyObject, _cmd: Sel, menu: &NSMenu, _event: &NSEvent) {
            unsafe {
                let parent = AnyClass::get(c"WKWebView").expect("system WebKit");
                let _: () = msg_send![super(this, parent), willOpenMenu: menu, withEvent: _event];
                menu.setAllowsContextMenuPlugIns(false);
                menu.setAutoenablesItems(false);
                let has_copy = menu.itemArray().iter().any(|item| item.action() == Some(sel!(copy:)));
                menu.removeAllItems();
                if has_copy {
                    let mtm = MainThreadMarker::new().expect("main thread");
                    let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str("복사"),
                        Some(sel!(copy:)),
                        &NSString::from_str(""),
                    );
                    menu.addItem(&item);
                }
            }
        }
        builder.add_method(sel!(scrollWheel:), wheel as extern "C" fn(_, _, _));
        builder.add_method(sel!(willOpenMenu:withEvent:), will_open_menu as extern "C" fn(_, _, _, _));
        builder.register()
    })
}
pub struct RichText {
    pub view: Retained<NSView>,
    sent: String,
    pub height: f64,
    pub ready: bool,
}
impl RichText {
    pub unsafe fn new() -> Self {
        let cls = wheel_web_view_class();
        let config_cls = objc2::runtime::AnyClass::get(c"WKWebViewConfiguration").unwrap();
        let config: Retained<AnyObject> = msg_send![config_cls, new];
        crate::theme::disable_writing_tools(&config);
        DATA_STORE.with(|store| { let _: () = msg_send![&config, setWebsiteDataStore:&**store]; });
        let scripts: Retained<AnyObject> = msg_send![&config, userContentController];
        COPY.with(|copy| { let _: () = msg_send![&scripts, addScriptMessageHandler:&**copy name:&*NSString::from_str("answerCopy")]; });
        let alloc: objc2::rc::Allocated<NSView> = msg_send![cls, alloc];
        let view: Retained<NSView> = msg_send![alloc, initWithFrame:rect(0.,0.,240.,24.) configuration:&*config];
        let _: () = msg_send![&view, setAllowsLinkPreview: false];
        let _: () = msg_send![&view, setValue:&*NSNumber::new_bool(false) forKey:&*NSString::from_str("drawsBackground")];
        NAVIGATION.with(|delegate| { let _: () = msg_send![&view, setNavigationDelegate:&**delegate]; });
        let _: Option<Retained<AnyObject>> = msg_send![&view, loadHTMLString:&*NSString::from_str(&shell()) baseURL:std::ptr::null::<NSURL>()];
        Self { view, sent: String::new(), height: 24., ready: false }
    }
    pub unsafe fn apply_theme(&self) {
        let script = format!("document.documentElement.style.cssText={}", serde_json::to_string(&theme_css_vars()).unwrap());
        let _: () = msg_send![&self.view, evaluateJavaScript:&*NSString::from_str(&script) completionHandler:std::ptr::null::<AnyObject>()];
    }
    // Called from the existing chat refresh timer; no additional native timer.
    pub unsafe fn update(&mut self, body: &str, finished: bool) -> bool {
        let title: Option<Retained<NSString>> = msg_send![&self.view, title];
        let Some(title) = title.map(|t| t.to_string()).filter(|t| t.starts_with("stology:")) else { return false };
        let mut changed = !self.ready;
        self.ready = true;
        if let Some(height) = title.strip_prefix("stology:").and_then(|v| v.parse::<f64>().ok()).filter(|h| h.is_finite() && *h > 0.) {
            if (height-self.height).abs() > 0.5 { self.height = height; changed = true; }
        }
        let key = format!("{finished}:{body}");
        if self.sent != key {
            let script = format!("window.presentAnswer({}, {})", serde_json::to_string(&content(body)).unwrap(), finished);
            let _: () = msg_send![&self.view, evaluateJavaScript:&*NSString::from_str(&script) completionHandler:std::ptr::null::<AnyObject>()];
            self.sent = key;
        }
        changed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn readable_blocks_and_diagram() {
        let html = content("# 제목\n\n**강조**와 `코드`\n\n- 하나\n\n|A|B|\n|-|-|\n|1|2|\n\n```mermaid\nflowchart TD\n A --> B\n```\n");
        for expected in ["<h1>","<strong>","<code>","<ul>","<table>","diagram-source", "A --&gt; B"] { assert!(html.contains(expected),"{expected}: {html}"); }
    }
    #[test] fn untrusted_markup_and_remote_resources_are_inert() {
        let html = content("<script>alert(1)</script>\n\n![alt](https://example.org/a.png) [click](javascript:alert%281%29)");
        for forbidden in ["<script", "<img", "href=", "src="] { assert!(!html.contains(forbidden),"{html}"); }
        assert!(html.contains("&lt;script&gt;"));
    }
    #[test] fn web_links_become_clickable() {
        let html = content("[문서](https://example.com/a?b=1&c=2) <https://auto.example> [대문자](HTTP://example.org)");
        for expected in [
            "<a class=\"link\" href=\"https://example.com/a?b=1&amp;c=2\">https://example.com/a?b=1&amp;c=2 · 문서</a>",
            "<a class=\"link\" href=\"https://auto.example\">https://auto.example</a>",
            "<a class=\"link\" href=\"HTTP://example.org\">HTTP://example.org · 대문자</a>",
        ] { assert!(html.contains(expected), "{expected}: {html}"); }
    }
    #[test] fn mail_addresses_stay_plain_text_in_answers() {
        let html = content("[메일](mailto:b@example.com) <a@example.com> mailto:c@example.com");
        assert!(!html.contains("<a ") && !html.contains("href="), "{html}");
        for shown in ["<span class=\"link\">mailto:b@example.com · 메일</span>", "<span class=\"link\">a@example.com</span>", "mailto:c@example.com"] { assert!(html.contains(shown), "{shown}: {html}"); }
        assert!(!web_link("mailto:b@example.com") && !web_link("MAILTO:b@example.com"));
    }
    #[test] fn other_addresses_stay_plain_text() {
        let html = content("[a](javascript:alert%281%29) [b](file:///etc/passwd) [c](../note.md) [d](data:text/html,x) [e](#top) <ftp://files.example>");
        assert!(!html.contains("<a ") && !html.contains("href="), "{html}");
        for shown in ["file:///etc/passwd · b", "../note.md · c", "<span class=\"link\">ftp://files.example</span>"] { assert!(html.contains(shown), "{shown}: {html}"); }
    }
    #[test] fn a_link_address_cannot_add_attributes() {
        let html = content("[q](https://example.com/\"onmouseover=\"alert(1))");
        assert!(html.contains("href=\"https://example.com/&quot;onmouseover=&quot;alert(1)\">"), "{html}");
    }
    #[test] fn written_urls_become_links_without_the_text_around_them() {
        let html = content("자세한 내용은 https://example.com/docs을 보세요. (HTTPS://example.org/a_(b)?x=1&y=2) **http://example.net/.**");
        for expected in [
            "내용은 <a class=\"link\" href=\"https://example.com/docs\">https://example.com/docs</a>을 보세요.",
            "(<a class=\"link\" href=\"HTTPS://example.org/a_(b)?x=1&amp;y=2\">HTTPS://example.org/a_(b)?x=1&amp;y=2</a>)",
            "<strong><a class=\"link\" href=\"http://example.net/\">http://example.net/</a>.</strong>",
        ] { assert!(html.contains(expected), "{expected}: {html}"); }
        assert_eq!(html.matches("<a ").count(), 3, "{html}");
        for (text, urls) in [("https://", vec![]), ("xhttp://example.com", vec![]), ("a http://b.example, https://c.example/d!", vec!["http://b.example", "https://c.example/d"])] {
            assert_eq!(bare_urls(text).into_iter().map(|r| &text[r]).collect::<Vec<_>>(), urls, "{text:?}");
        }
    }
    #[test] fn urls_in_code_and_existing_links_are_left_alone() {
        let html = content("`https://code.example` [https://label.example](https://dest.example)\n\n```\nhttps://block.example\n```\n");
        assert_eq!(html.matches("<a ").count(), 1, "{html}");
        assert!(html.contains("href=\"https://dest.example\">https://dest.example · https://label.example</a>"), "{html}");
    }
    #[test] fn the_answer_view_only_loads_itself_and_hands_clicked_links_to_the_browser() {
        for (clicked, url, expected) in [
            (false, "about:blank", Navigation::Load),
            (true, "https://example.com/a", Navigation::OpenInBrowser),
            (true, "http://example.com/", Navigation::OpenInBrowser),
            (true, "mailto:a@example.com", Navigation::Refuse),
            (true, "file:///etc/passwd", Navigation::Refuse),
            (true, "javascript:alert(1)", Navigation::Refuse),
            (true, "about:blank", Navigation::Refuse),
            (true, "", Navigation::Refuse),
            // 스크립트나 차트가 일으킨 이동은 주소가 무엇이든 따르지 않는다.
            (false, "https://example.com/a", Navigation::Refuse),
            (false, "file:///etc/passwd", Navigation::Refuse),
        ] { assert_eq!(navigation(clicked, url), expected, "{clicked} {url:?}"); }
    }
    #[test] fn copy_requests_carry_text_or_an_area_of_the_view() {
        assert_eq!(copy_request(r#"{"text":"fn main() {}\n"}"#), Some(CopyRequest::Text("fn main() {}\n".into())));
        assert_eq!(copy_request(r#"{"code":"a\n","info":"rust"}"#), Some(CopyRequest::Code { info: "rust".into(), code: "a\n".into() }));
        assert!(content("```rust title\nfn a() {}\n```\n").contains("data-info=\"rust title\""));
        assert_eq!(copy_request(r#"{"image":{"x":-2,"y":10.5,"width":300,"height":120}}"#), Some(CopyRequest::Image(rect(0., 10.5, 300., 120.))));
        for bad in ["", "{}", r#"{"image":{"x":0,"y":0,"width":0,"height":10}}"#, r#"{"image":{"x":0,"y":0,"width":10}}"#, r#"{"text":3}"#] {
            assert_eq!(copy_request(bad), None, "{bad}");
        }
    }
    fn numbered(start: u64, count: u64) -> String {
        (start..start + count).map(|n| format!("{n}. 항목\n")).collect()
    }
    #[test] fn single_digit_ordered_lists_keep_default_margin() {
        let html = content(&numbered(1, 9));
        assert!(html.contains("<ol>") && !html.contains("digits-"), "{html}");
        assert!(content(&numbered(3, 7)).contains("<ol start=\"3\">"));
        assert!(!content("- 하나\n- 둘\n").contains("digits-"));
    }
    #[test] fn multi_digit_ordered_lists_get_wider_margin() {
        assert!(content(&numbered(1, 12)).contains("<ol class=\"digits-2\">"));
        assert!(content(&numbered(9, 3)).contains("<ol class=\"digits-2\" start=\"9\">"));
        assert!(content(&numbered(98, 3)).contains("<ol class=\"digits-3\" start=\"98\">"));
        // 끝나지 않은 스트리밍 목록도 지금까지의 마지막 번호로 판단한다.
        assert!(content("1. a\n2. b\n3. c\n4. d\n5. e\n6. f\n7. g\n8. h\n9. i\n10. 쓰는 중").contains("digits-2"));
    }
    #[test] fn nested_lists_are_counted_separately() {
        let mut source = String::from("1. 바깥\n");
        for n in 1..=11 { source.push_str(&format!("   {n}. 안쪽\n")); }
        source.push_str("2. 바깥\n");
        let html = content(&source);
        assert!(html.starts_with("<ol>"), "{html}");
        assert_eq!(html.matches("digits-2").count(), 1, "{html}");
    }
    #[test] fn unfinished_fence_and_unicode_survive() {
        assert!(content("```mermaid\n한글 <노드>").contains("한글 &lt;노드&gt;"));
        assert!(content("```rust\nlet a = 1;\n```").contains("language-rust"));
    }
    #[test] fn fenced_code_is_coloured_by_language() {
        let rust = content("```rs\nfn main() { let a = \"<b>\"; }\n```\n");
        assert!(rust.contains("class=\"language-rust\""), "{rust}");
        assert!(rust.contains("<span style=\"color:#"), "{rust}");
        assert!(rust.contains("&lt;b&gt;") && !rust.contains("<b>"), "{rust}");
        let plain = content("```text\nfn main() {}\n```\n");
        assert!(!plain.contains("<span style") && plain.contains("<pre><code>fn main() {}"), "{plain}");
        assert!(rust.contains("<div class=\"code-language\">Rust</div>"), "{rust}");
        assert!(!plain.contains("code-language"), "{plain}");
        let guessed = content("```\nimport org.jspecify.annotations.NullMarked;\npublic class A {}\n```\n");
        assert!(guessed.contains("<div class=\"code-language\">Java</div>"), "{guessed}");
        let unknown = content("```nosuchlang\n<x>\n```\n");
        assert!(!unknown.contains("<span style") && unknown.contains("&lt;x&gt;"), "{unknown}");
        assert!(unknown.contains("<div class=\"code-language\">nosuchlang</div>"), "{unknown}");
        let inline = content("`let a = 1;`");
        assert!(!inline.contains("<span style"), "{inline}");
    }
}
