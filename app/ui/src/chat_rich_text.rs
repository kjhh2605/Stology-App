//! Local, read-only presentation. Stored/copyable answers remain Markdown.
use super::*;
use objc2::DefinedClass;
use pulldown_cmark::{
    html, Alignment, CodeBlockKind, CowStr, Event, HeadingLevel, LinkType, Options, Parser, Tag,
    TagEnd, TextMergeStream,
};
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

const MD_OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS);

static RELAYOUT_HOOK: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);
static WKWEBVIEW_CREATED_COUNT: AtomicUsize = AtomicUsize::new(0);
static MARKDOWN_TAIL_PARSE_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Register a callback invoked when an async diagram snapshot or disclosure toggle requires relayout.
pub fn set_relayout_hook(hook: fn()) {
    if let Ok(mut guard) = RELAYOUT_HOOK.lock() {
        *guard = Some(hook);
    }
}

fn notify_relayout() {
    // Copy the hook out first: it may re-enter and ask for another relayout.
    let hook = RELAYOUT_HOOK.lock().ok().and_then(|guard| *guard);
    if let Some(hook) = hook {
        hook();
    }
}

#[allow(dead_code)]
pub fn wkwebview_created_count() -> usize {
    WKWEBVIEW_CREATED_COUNT.load(Ordering::Relaxed)
}

#[allow(dead_code)]
pub fn reset_perf_counters() {
    WKWEBVIEW_CREATED_COUNT.store(0, Ordering::Relaxed);
    MARKDOWN_TAIL_PARSE_COUNT.store(0, Ordering::Relaxed);
}

#[allow(dead_code)]
pub fn markdown_tail_parse_count() -> usize {
    MARKDOWN_TAIL_PARSE_COUNT.load(Ordering::Relaxed)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn content(source: &str) -> String {
    let mut diagram = false;
    let mut anchor = false;
    let parser = Parser::new_ext(source, MD_OPTIONS);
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
#[cfg_attr(not(test), allow(dead_code))]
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
#[cfg_attr(not(test), allow(dead_code))]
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
fn bare_urls(text: &str) -> Vec<Range<usize>> {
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
            Event::End(TagEnd::CodeBlock | TagEnd::Link | TagEnd::Image) => literal = literal.saturating_sub(1),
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
#[cfg_attr(not(test), allow(dead_code))]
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
/// Initial shell HTML without inline mermaid.min.js (lazy-injected only when rendering diagrams).
pub(crate) fn shell() -> String {
    format!(r#"<!doctype html><html lang="ko"><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-stology'; style-src 'unsafe-inline'; img-src data:; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none'"><style>
:root{{{}}}
html,body{{margin:0;padding:0;background:transparent;color:var(--ink);font:13px/1.65 -apple-system,BlinkMacSystemFont,sans-serif;overflow-wrap:anywhere}}
#answer{{display:flow-root}}p{{margin:0 0 10px}}h1,h2,h3,h4,h5,h6{{line-height:1.4;margin:16px 0 8px;font-weight:700}}h1{{font-size:20px}}h2{{font-size:17px}}h3{{font-size:15px}}h4,h5,h6{{font-size:13px}}#answer>:first-child{{margin-top:0}}#answer>:last-child{{margin-bottom:0}}
ul,ol{{padding-left:22px;margin:8px 0}}ol.digits-2{{padding-left:30px}}ol.digits-3{{padding-left:38px}}li{{margin:4px 0}}li>p{{margin:0}}blockquote{{border-left:3px solid var(--quote-border);margin:10px 0;padding:2px 10px;color:var(--muted)}}code{{font:12px/1.6 ui-monospace,monospace;background:var(--code-inline);padding:2px 4px;border-radius:4px}}pre{{background:var(--code-bg);border-radius:8px;padding:10px;overflow:auto;white-space:pre;margin:10px 0}}pre code{{padding:0;background:none}}.code{{background:var(--code-bg);border-radius:8px;margin:10px 0}}.code>pre{{margin:0;background:none}}.code-language{{font:600 11px/1 -apple-system,BlinkMacSystemFont,sans-serif;color:var(--code-lang);padding:9px 10px 0}}.code-language+pre{{padding-top:7px}}table{{border-collapse:collapse;font-size:12px;width:100%;margin:10px 0}}th,td{{border:1px solid var(--border);padding:6px;text-align:left;min-width:32px}}th{{background:var(--th-bg)}}hr{{border:0;border-top:1px solid var(--border);margin:14px 0}}.link{{color:var(--accent)}}.diagram{{overflow:auto;margin:10px 0;padding:8px;background:var(--diagram-bg);border-radius:8px}}.diagram svg{{max-width:100%;height:auto;display:block;margin:auto}}.diagram-render{{display:inline-block;padding:0;margin:0;background:transparent}}.diagram-render svg{{max-width:100%;height:auto;display:block}}summary{{color:var(--muted);font-size:11px;cursor:pointer}}::-webkit-scrollbar{{width:15px;height:15px;background:transparent}}::-webkit-scrollbar-track,::-webkit-scrollbar-corner{{background:transparent}}::-webkit-scrollbar-thumb{{background:rgba(0,0,0,.26);background-clip:padding-box;border:3.375px solid transparent;border-radius:7.5px}}.notice{{font-size:11px;color:var(--muted)}}
a.link{{text-decoration:none;cursor:pointer}}a.link:hover{{text-decoration:underline}}
.code{{position:relative}}button.copy{{font:500 11px/1 -apple-system,BlinkMacSystemFont,sans-serif;color:var(--copy-ink);background:rgba(255,255,255,.78);border:1px solid var(--copy-border);border-radius:5px;padding:3px 7px;cursor:pointer;opacity:0;transition:opacity .12s}}button.copy:hover{{color:var(--accent-hover);background:#fff}}button.copy.done{{color:var(--accent);opacity:1}}.code>button.copy{{position:absolute;top:5px;right:6px}}.code:hover>button.copy,.diagram:hover button.copy{{opacity:1}}.diagram-actions{{float:right;display:flex;gap:4px;margin-top:8px}}.diagram>details{{margin-top:8px}}
</style></head><body><main id="answer"></main><script nonce="stology">{}</script></body></html>"#,
        theme_css_vars(),
        include_str!("chat_rich_text.js"),
    )
}
fn mermaid_js() -> &'static str {
    include_str!("../../assets/chat/mermaid.min.js")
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
    static DIAGRAM_HOSTS: RefCell<HashMap<usize, Weak<RefCell<DiagramShared>>>> = RefCell::new(HashMap::new());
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
        extern "C" fn did_finish(_this: &AnyObject, _cmd: Sel, web: &AnyObject, _nav: Option<&AnyObject>) {
            unsafe {
                let ptr = web as *const AnyObject as usize;
                let shared = DIAGRAM_HOSTS.with(|hosts| hosts.borrow().get(&ptr).and_then(Weak::upgrade));
                if let Some(shared) = shared {
                    shared.borrow_mut().page_loaded = true;
                    DiagramRenderer::pump(&shared);
                }
            }
        }
        let mut builder = objc2::runtime::ClassBuilder::new(c"StologyAnswerNavigation", NSObject::class()).expect("unique class");
        if let Some(protocol) = objc2::runtime::AnyProtocol::get(c"WKNavigationDelegate") {
            builder.add_protocol(protocol);
        }
        builder.add_method(sel!(webView:decidePolicyForNavigationAction:decisionHandler:), decide as extern "C" fn(_, _, _, _, _));
        builder.add_method(sel!(webView:didFinishNavigation:), did_finish as extern "C" fn(_, _, _, _));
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
unsafe fn copy_code_to_pasteboard(info: &str, code: &str) {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.setString_forType(&NSString::from_str(code), NSPasteboardTypeString);
    let block = crate::editor::fenced_code(info, code);
    board.setString_forType(&NSString::from_str(&block), &NSString::from_str(crate::editor::NOTE_BLOCKS_TYPE));
}
thread_local! {
    // 답변 뷰의 `answerCopy` 메시지를 받는다. 상태가 없어 모든 답변 뷰가 하나를 같이 쓴다.
    static COPY: Retained<AnyObject> = unsafe {
        extern "C" fn receive(_this: &AnyObject, _cmd: Sel, _controller: &AnyObject, message: &AnyObject) {
            unsafe {
                let body: Option<Retained<AnyObject>> = msg_send![message, body];
                let Some(body) = body.and_then(|b| b.downcast::<NSString>().ok()) else { return };
                let body_str = body.to_string();
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body_str) {
                    if let Some(diag) = value.get("diagram_ready").filter(|v| v.is_object()) {
                        let web: Option<Retained<AnyObject>> = msg_send![message, webView];
                        if let Some(web) = web {
                            let ptr = Retained::as_ptr(&web) as usize;
                            let shared = DIAGRAM_HOSTS.with(|hosts| hosts.borrow().get(&ptr).and_then(Weak::upgrade));
                            if let Some(shared) = shared {
                                DiagramRenderer::on_diagram_ready(&shared, &web, diag);
                            }
                        }
                        return;
                    }
                }
                match copy_request(&body_str) {
                    Some(CopyRequest::Text(text)) => {
                        let board = NSPasteboard::generalPasteboard();
                        board.clearContents();
                        board.setString_forType(&NSString::from_str(&text), NSPasteboardTypeString);
                    }
                    Some(CopyRequest::Code { info, code }) => {
                        copy_code_to_pasteboard(&info, &code);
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
        builder.add_method(sel!(scrollWheel:), wheel as extern "C" fn(_, _, _));
        builder.register()
    })
}

// ============================================================================
// Single Shared WKWebView Offscreen Diagram Renderer (at most 1 per Messages)
// ============================================================================

#[derive(Clone, PartialEq, Eq, Hash)]
struct DiagramKey {
    code: String,
    theme: &'static str,
}

struct DiagramJob {
    key: DiagramKey,
    max_width: f64,
}

#[derive(Clone)]
enum DiagramOutcome {
    Ready(Retained<NSImage>),
    Failed,
}

struct DiagramShared {
    web: Option<Retained<NSView>>,
    web_ptr: usize,
    page_loaded: bool,
    mermaid_loaded: bool,
    mermaid_loading: bool,
    next_id: u64,
    cache: HashMap<DiagramKey, DiagramOutcome>,
    queue: VecDeque<DiagramJob>,
    in_flight: Option<(u64, DiagramKey)>,
    dirty_ready: bool,
}

pub struct DiagramRenderer {
    shared: Rc<RefCell<DiagramShared>>,
}

impl DiagramRenderer {
    pub fn new() -> Self {
        Self {
            shared: Rc::new(RefCell::new(DiagramShared {
                web: None,
                web_ptr: 0,
                page_loaded: false,
                mermaid_loaded: false,
                mermaid_loading: false,
                next_id: 1,
                cache: HashMap::new(),
                queue: VecDeque::new(),
                in_flight: None,
                dirty_ready: false,
            })),
        }
    }

    pub fn has_web_view(&self) -> bool {
        self.shared.borrow().web.is_some()
    }

    pub fn mermaid_loaded(&self) -> bool {
        self.shared.borrow().mermaid_loaded
    }

    pub fn take_ready(&self) -> bool {
        let mut s = self.shared.borrow_mut();
        std::mem::take(&mut s.dirty_ready)
    }

    pub unsafe fn apply_theme(&self) {
        let s = self.shared.borrow();
        let Some(web) = &s.web else { return };
        let script = format!(
            "document.documentElement.style.cssText={};true;",
            serde_json::to_string(&theme_css_vars()).unwrap()
        );
        let _: () = msg_send![&**web, evaluateJavaScript:&*NSString::from_str(&script) completionHandler:std::ptr::null::<AnyObject>()];
    }

    fn lookup(&self, code: &str) -> Option<DiagramOutcome> {
        let key = DiagramKey {
            code: code.to_owned(),
            theme: crate::theme::current().key(),
        };
        self.shared.borrow().cache.get(&key).cloned()
    }

    unsafe fn request(&mut self, host: Option<&NSView>, code: &str, max_width: f64) {
        let key = DiagramKey {
            code: code.to_owned(),
            theme: crate::theme::current().key(),
        };
        {
            let mut s = self.shared.borrow_mut();
            if s.cache.contains_key(&key) {
                return;
            }
            if s.in_flight.as_ref().is_some_and(|(_, k)| k == &key)
                || s.queue.iter().any(|j| j.key == key)
            {
                return;
            }
            s.queue.push_back(DiagramJob { key, max_width });
            if s.web.is_none() {
                let web = Self::create_shared_web(host, max_width);
                let ptr = Retained::as_ptr(&web) as usize;
                s.web_ptr = ptr;
                s.web = Some(web);
                DIAGRAM_HOSTS.with(|hosts| {
                    hosts.borrow_mut().insert(ptr, Rc::downgrade(&self.shared));
                });
            }
        }
        Self::pump(&self.shared);
    }

    unsafe fn create_shared_web(host: Option<&NSView>, max_width: f64) -> Retained<NSView> {
        WKWEBVIEW_CREATED_COUNT.fetch_add(1, Ordering::Relaxed);
        let cls = wheel_web_view_class();
        let config_cls = objc2::runtime::AnyClass::get(c"WKWebViewConfiguration").unwrap();
        let config: Retained<AnyObject> = msg_send![config_cls, new];
        crate::theme::disable_writing_tools(&config);
        DATA_STORE.with(|store| {
            let _: () = msg_send![&config, setWebsiteDataStore:&**store];
        });
        let scripts: Retained<AnyObject> = msg_send![&config, userContentController];
        COPY.with(|copy| {
            let _: () = msg_send![&scripts, addScriptMessageHandler:&**copy name:&*NSString::from_str("answerCopy")];
        });
        let alloc: objc2::rc::Allocated<NSView> = msg_send![cls, alloc];
        let view: Retained<NSView> = msg_send![
            alloc,
            initWithFrame: rect(-10000., -10000., max_width.max(520.), 2400.)
            configuration: &*config
        ];
        let _: () = msg_send![&view, setAllowsLinkPreview: false];
        let _: () = msg_send![&view, setValue:&*NSNumber::new_bool(false) forKey:&*NSString::from_str("drawsBackground")];
        let _: () = msg_send![&view, setAccessibilityElement: false];
        NAVIGATION.with(|delegate| {
            let _: () = msg_send![&view, setNavigationDelegate:&**delegate];
        });
        if let Some(host) = host {
            host.addSubview(&view);
        }
        let _: Option<Retained<AnyObject>> = msg_send![
            &view,
            loadHTMLString: &*NSString::from_str(&shell())
            baseURL: std::ptr::null::<NSURL>()
        ];
        view
    }

    unsafe fn pump(shared: &Rc<RefCell<DiagramShared>>) {
        enum Action {
            None,
            LoadMermaid(Retained<NSView>),
            Render {
                web: Retained<NSView>,
                id: u64,
                code: String,
                max_width: f64,
            },
        }
        let action = {
            let mut s = shared.borrow_mut();
            if !s.page_loaded {
                if let Some(web) = &s.web {
                    let title: Option<Retained<NSString>> = msg_send![&**web, title];
                    if title.is_some_and(|t| t.to_string().starts_with("stology:")) {
                        s.page_loaded = true;
                    }
                }
            }
            if !s.page_loaded || s.in_flight.is_some() || s.mermaid_loading {
                Action::None
            } else if !s.mermaid_loaded {
                if let Some(web) = s.web.clone() {
                    s.mermaid_loading = true;
                    Action::LoadMermaid(web)
                } else {
                    Action::None
                }
            } else {
                while let Some(front) = s.queue.front() {
                    if s.cache.contains_key(&front.key) {
                        s.queue.pop_front();
                    } else {
                        break;
                    }
                }
                if let (Some(web), Some(job)) = (s.web.clone(), s.queue.pop_front()) {
                    let id = s.next_id;
                    s.next_id += 1;
                    let code = job.key.code.clone();
                    let max_width = job.max_width;
                    s.in_flight = Some((id, job.key));
                    Action::Render {
                        web,
                        id,
                        code,
                        max_width,
                    }
                } else {
                    Action::None
                }
            }
        };

        match action {
            Action::None => {}
            Action::LoadMermaid(web) => {
                let raw = mermaid_js();
                let mut js = String::with_capacity(raw.len() + 48);
                js.push_str(raw);
                js.push_str("\n;if(window.initMermaid)window.initMermaid();true;");
                let weak = Rc::downgrade(shared);
                let done = block2::RcBlock::new(move |_res: *mut AnyObject, _err: *mut AnyObject| {
                    if let Some(shared) = weak.upgrade() {
                        {
                            let mut s = shared.borrow_mut();
                            s.mermaid_loading = false;
                            s.mermaid_loaded = true;
                        }
                        Self::pump(&shared);
                    }
                });
                let _: () = msg_send![&web, evaluateJavaScript:&*NSString::from_str(&js) completionHandler:&*done];
            }
            Action::Render {
                web,
                id,
                code,
                max_width,
            } => {
                let frame = web.frame();
                let target_w = max_width.max(480.);
                if (frame.size.width - target_w).abs() > 1.0 {
                    web.setFrame(rect(-10000., -10000., target_w, frame.size.height.max(2400.)));
                }
                let script = format!(
                    "window.renderMermaid({id}, {}, {});true;",
                    serde_json::to_string(&code).unwrap(),
                    max_width.max(240.),
                );
                let _: () = msg_send![&web, evaluateJavaScript:&*NSString::from_str(&script) completionHandler:std::ptr::null::<AnyObject>()];
            }
        }
    }

    unsafe fn on_diagram_ready(
        shared: &Rc<RefCell<DiagramShared>>,
        web: &AnyObject,
        diag: &serde_json::Value,
    ) {
        let id = diag["id"].as_u64().unwrap_or(0);
        let ok = diag["ok"].as_bool().unwrap_or(false);
        let key_opt = {
            let s = shared.borrow();
            match &s.in_flight {
                Some((cur_id, key)) if *cur_id == id => Some(key.clone()),
                _ => None,
            }
        };
        let Some(key) = key_opt else { return };
        let [x, y, w, h] = ["x", "y", "width", "height"]
            .map(|k| diag[k].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0));
        if !ok || w < 1.0 || h < 1.0 {
            {
                let mut s = shared.borrow_mut();
                s.cache.insert(key, DiagramOutcome::Failed);
                s.in_flight = None;
                s.dirty_ready = true;
            }
            Self::pump(shared);
            notify_relayout();
            return;
        }
        let Some(web_view) = shared.borrow().web.clone() else {
            return;
        };
        let frame = web_view.frame();
        if w + x + 16. > frame.size.width || h + y + 16. > frame.size.height {
            web_view.setFrame(rect(
                -10000.,
                -10000.,
                (x + w + 16.).max(frame.size.width),
                (y + h + 16.).max(frame.size.height),
            ));
        }
        let area = rect(x.max(0.0), y.max(0.0), w, h);
        let config: Retained<AnyObject> = msg_send![
            objc2::runtime::AnyClass::get(c"WKSnapshotConfiguration").unwrap(),
            new
        ];
        let _: () = msg_send![&config, setRect: area];
        let weak = Rc::downgrade(shared);
        let done = block2::RcBlock::new(move |image: *mut NSImage, _error: *mut AnyObject| {
            if let Some(shared) = weak.upgrade() {
                {
                    let mut s = shared.borrow_mut();
                    let outcome = match image.as_ref() {
                        Some(img) => {
                            let retained = Retained::retain(img as *const NSImage as *mut NSImage);
                            match retained {
                                Some(img) => DiagramOutcome::Ready(img),
                                None => DiagramOutcome::Failed,
                            }
                        }
                        None => DiagramOutcome::Failed,
                    };
                    s.cache.insert(key.clone(), outcome);
                    s.in_flight = None;
                    s.dirty_ready = true;
                }
                Self::pump(&shared);
                notify_relayout();
            }
        });
        let _: () = msg_send![web, takeSnapshotWithConfiguration:&*config completionHandler:&*done];
    }
}

impl Drop for DiagramRenderer {
    fn drop(&mut self) {
        let mut s = self.shared.borrow_mut();
        if s.web_ptr != 0 {
            let ptr = s.web_ptr;
            DIAGRAM_HOSTS.with(|hosts| {
                hosts.borrow_mut().remove(&ptr);
            });
        }
        if let Some(web) = s.web.take() {
            unsafe {
                let _: () = msg_send![&*web, stopLoading];
                web.removeFromSuperview();
            }
        }
    }
}

// ============================================================================
// Native AnswerTextView (NSTextView subclass with ADR-056 link safety + draw)
// ============================================================================

fn hex_color(hex: &str) -> Retained<NSColor> {
    let s = hex.trim_start_matches('#');
    if s.len() >= 6 {
        let r = u8::from_str_radix(&s[0..2], 16).unwrap_or(0) as f64 / 255.0;
        let g = u8::from_str_radix(&s[2..4], 16).unwrap_or(0) as f64 / 255.0;
        let b = u8::from_str_radix(&s[4..6], 16).unwrap_or(0) as f64 / 255.0;
        NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0)
    } else {
        NSColor::labelColor()
    }
}

fn quote_depth_attr() -> Retained<NSString> {
    NSString::from_str("StologyQuoteDepth")
}

fn rule_attr() -> Retained<NSString> {
    NSString::from_str("StologyRule")
}

define_class!(
    #[unsafe(super(NSTextView, NSText, NSView, NSResponder))]
    #[name = "StologyAnswerTextView"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<NSRange>>]
    struct AnswerTextView;

    unsafe impl NSObjectProtocol for AnswerTextView {}

    impl AnswerTextView {
        #[unsafe(method(clickedOnLink:atIndex:))]
        unsafe fn clicked_on_link(&self, link: &AnyObject, _index: usize) {
            let address = link
                .downcast_ref::<NSString>()
                .map(|s| s.to_string())
                .or_else(|| {
                    link.downcast_ref::<NSURL>()
                        .and_then(|u| u.absoluteString())
                        .map(|s| s.to_string())
                });
            if let Some(addr) = address.filter(|a| web_link(a)) {
                if let Some(url) = NSURL::URLWithString(&NSString::from_str(&addr)) {
                    NSWorkspace::sharedWorkspace().openURL(&url);
                }
            }
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            unsafe {
                let _: () = msg_send![super(self), updateTrackingAreas];
                theme::track_bounds(
                    self,
                    NSTrackingAreaOptions::MouseMoved
                        | NSTrackingAreaOptions::MouseEnteredAndExited
                        | NSTrackingAreaOptions::ActiveInKeyWindow,
                );
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            unsafe {
                self.update_link_hover(Some(event));
                let _: () = msg_send![super(self), mouseMoved: event];
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            unsafe {
                self.update_link_hover(None);
                let _: () = msg_send![super(self), mouseExited: event];
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            unsafe {
                self.draw_decorations(dirty);
                let _: () = msg_send![super(self), drawRect: dirty];
            }
        }
    }
);

impl AnswerTextView {
    unsafe fn new_view() -> Retained<AnswerTextView> {
        let allocated = AnswerTextView::alloc(mtm()).set_ivars(Cell::new(None));
        let view: Retained<AnswerTextView> =
            msg_send![super(allocated), initWithFrame: rect(0., 0., 240., 24.)];
        view.setRichText(true);
        view.setImportsGraphics(false);
        view.setEditable(false);
        view.setSelectable(true);
        view.setDrawsBackground(false);
        view.setAutomaticLinkDetectionEnabled(false);
        view.setAutomaticDataDetectionEnabled(false);
        view.setAutomaticQuoteSubstitutionEnabled(false);
        view.setAutomaticDashSubstitutionEnabled(false);
        view.setAutomaticTextReplacementEnabled(false);
        view.setAutomaticSpellingCorrectionEnabled(false);
        theme::disable_writing_tools(&view);
        view.setHorizontallyResizable(false);
        view.setVerticallyResizable(false);
        view.setTextContainerInset(NSSize::new(0., 0.));
        if let Some(c) = view.textContainer() {
            c.setLineFragmentPadding(0.);
            c.setWidthTracksTextView(false);
        }
        view.setLinkTextAttributes(Some(&NSDictionary::from_slices(
            &[NSCursorAttributeName],
            &[&*NSCursor::pointingHandCursor() as &AnyObject],
        )));
        view
    }

    unsafe fn clear_hover(&self) {
        if let Some(old) = self.ivars().replace(None) {
            if let (Some(storage), Some(layout)) = (self.textStorage(), self.layoutManager()) {
                let len = storage.length();
                if old.location < len {
                    let clamped = NSRange::new(old.location, old.length.min(len - old.location));
                    if clamped.length > 0 {
                        layout.removeTemporaryAttribute_forCharacterRange(
                            NSUnderlineStyleAttributeName,
                            clamped,
                        );
                    }
                }
            }
        }
    }

    unsafe fn update_link_hover(&self, event: Option<&NSEvent>) {
        let Some(event) = event else {
            self.clear_hover();
            return;
        };
        let (Some(storage), Some(layout), Some(container)) =
            (self.textStorage(), self.layoutManager(), self.textContainer())
        else {
            self.clear_hover();
            return;
        };
        let total_len = storage.length();
        if total_len == 0 {
            self.clear_hover();
            return;
        }
        let pt = self.convertPoint_fromView(event.locationInWindow(), None);
        let mut fraction: f64 = 0.0;
        let idx: usize = msg_send![
            &*layout,
            characterIndexForPoint: pt,
            inTextContainer: &*container,
            fractionOfDistanceBetweenInsertionPoints: &mut fraction
        ];
        let mut next_range = None;
        if idx < total_len {
            let mut eff = NSRange::new(0, 0);
            let link: Option<Retained<AnyObject>> = msg_send![
                &*storage,
                attribute: NSLinkAttributeName,
                atIndex: idx,
                effectiveRange: &mut eff
            ];
            if link.is_some() && eff.length > 0 {
                let gr = layout.glyphRangeForCharacterRange_actualCharacterRange(
                    eff,
                    std::ptr::null_mut(),
                );
                let bounds = layout.boundingRectForGlyphRange_inTextContainer(gr, &container);
                if pt.x >= bounds.origin.x
                    && pt.x <= bounds.origin.x + bounds.size.width
                    && pt.y >= bounds.origin.y
                    && pt.y <= bounds.origin.y + bounds.size.height
                {
                    next_range = Some(eff);
                }
            }
        }
        let old_range = self.ivars().get();
        if old_range == next_range {
            return;
        }
        self.clear_hover();
        if let Some(new_r) = next_range {
            let one = NSNumber::new_isize(1);
            let attrs = NSDictionary::from_slices(
                &[NSUnderlineStyleAttributeName],
                &[&*one as &AnyObject],
            );
            layout.addTemporaryAttributes_forCharacterRange(&attrs, new_r);
            self.ivars().set(Some(new_r));
        }
    }

    unsafe fn draw_decorations(&self, dirty: NSRect) {
        let (Some(storage), Some(layout), Some(container)) =
            (self.textStorage(), self.layoutManager(), self.textContainer())
        else {
            return;
        };
        let len = storage.length();
        if len == 0 {
            return;
        }
        let glyph_range = layout.glyphRangeForBoundingRect_inTextContainer(dirty, &container);
        if glyph_range.length == 0 {
            return;
        }
        let char_range =
            layout.characterRangeForGlyphRange_actualGlyphRange(glyph_range, std::ptr::null_mut());
        let end = (char_range.location + char_range.length).min(len);
        if char_range.location >= end {
            return;
        }

        let p = crate::theme::palette();
        let quote_color = hex_color(p.css_quote_border);
        let q_key = quote_depth_attr();
        let mut idx = char_range.location;
        while idx < end {
            let mut eff = NSRange::new(0, 0);
            let val: Option<Retained<NSNumber>> = msg_send![
                &*storage,
                attribute: &*q_key,
                atIndex: idx,
                longestEffectiveRange: &mut eff,
                inRange: NSRange::new(char_range.location, end - char_range.location)
            ];
            if let Some(depth) = val.map(|n| n.unsignedIntegerValue()).filter(|&d| d > 0) {
                let gr = layout.glyphRangeForCharacterRange_actualCharacterRange(
                    eff,
                    std::ptr::null_mut(),
                );
                let rect = layout.boundingRectForGlyphRange_inTextContainer(gr, &container);
                quote_color.setFill();
                for d in 0..depth {
                    let bar = NSRect::new(
                        NSPoint::new(d as f64 * 12.0, rect.origin.y + 1.0),
                        NSSize::new(3.0, (rect.size.height - 2.0).max(2.0)),
                    );
                    NSBezierPath::fillRect(bar);
                }
            }
            let next = eff.location + eff.length;
            idx = if next > idx { next } else { idx + 1 };
        }

        let rule_color = hex_color(p.css_border);
        let r_key = rule_attr();
        let mut idx = char_range.location;
        let width = self.bounds().size.width;
        while idx < end {
            let mut eff = NSRange::new(0, 0);
            let val: Option<Retained<NSNumber>> = msg_send![
                &*storage,
                attribute: &*r_key,
                atIndex: idx,
                longestEffectiveRange: &mut eff,
                inRange: NSRange::new(char_range.location, end - char_range.location)
            ];
            if val.is_some_and(|n| n.boolValue()) {
                let gr = layout.glyphRangeForCharacterRange_actualCharacterRange(
                    eff,
                    std::ptr::null_mut(),
                );
                if gr.length > 0 {
                    let line_rect =
                        layout.lineFragmentRectForGlyphAtIndex_effectiveRange(gr.location, std::ptr::null_mut());
                    rule_color.setFill();
                    let y = (line_rect.origin.y + line_rect.size.height * 0.5).floor();
                    NSBezierPath::fillRect(NSRect::new(
                        NSPoint::new(0.0, y),
                        NSSize::new(width, 1.0),
                    ));
                }
            }
            let next = eff.location + eff.length;
            idx = if next > idx { next } else { idx + 1 };
        }
    }
}

// ============================================================================
// Native CodeBlockView (language badge + horizontal scroll + syntect + 복사)
// ============================================================================

define_class!(
    #[unsafe(super(NSScrollView, NSView, NSResponder))]
    #[name = "StologyCodeScrollView"]
    #[thread_kind = MainThreadOnly]
    struct CodeScrollView;

    unsafe impl NSObjectProtocol for CodeScrollView {}

    impl CodeScrollView {
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            unsafe {
                if event.scrollingDeltaY().abs() >= event.scrollingDeltaX().abs() {
                    if let Some(next) = self.nextResponder() {
                        let _: () = msg_send![&next, scrollWheel: event];
                        return;
                    }
                }
                let _: () = msg_send![super(self), scrollWheel: event];
            }
        }
    }
);

struct CodeCopyPayload {
    info: String,
    code: String,
    generation: u64,
    label: &'static str,
    diagram_image: Option<Retained<NSImage>>,
}

define_class!(
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder))]
    #[name = "StologyRichCopyButton"]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<CodeCopyPayload>]
    struct RichCopyButton;

    unsafe impl NSObjectProtocol for RichCopyButton {}

    impl RichCopyButton {
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::pointingHandCursor());
        }

        #[unsafe(method(onCopy:))]
        fn on_copy(&self, _sender: Option<&AnyObject>) {
            unsafe {
                let gen = {
                    let mut payload = self.ivars().borrow_mut();
                    payload.generation += 1;
                    if let Some(img) = &payload.diagram_image {
                        copy_image(img);
                    } else {
                        copy_code_to_pasteboard(&payload.info, &payload.code);
                    }
                    payload.generation
                };
                self.style_title("복사됨", true);
                let _: Retained<NSTimer> = msg_send![
                    NSTimer::class(),
                    scheduledTimerWithTimeInterval: 1.2f64,
                    target: self,
                    selector: sel!(resetLabel:),
                    userInfo: &*NSNumber::new_u64(gen),
                    repeats: false
                ];
            }
        }

        #[unsafe(method(resetLabel:))]
        fn reset_label(&self, timer: &NSTimer) {
            unsafe {
                let info: Option<Retained<AnyObject>> = msg_send![timer, userInfo];
                let expected = info
                    .and_then(|v| v.downcast::<NSNumber>().ok())
                    .map(|n| n.unsignedLongLongValue())
                    .unwrap_or(0);
                let payload = self.ivars().borrow();
                if payload.generation == expected {
                    self.style_title(payload.label, false);
                }
            }
        }
    }
);

impl RichCopyButton {
    unsafe fn new_button(label: &'static str, info: &str, code: &str) -> Retained<RichCopyButton> {
        let allocated = RichCopyButton::alloc(mtm()).set_ivars(RefCell::new(CodeCopyPayload {
            info: info.to_owned(),
            code: code.to_owned(),
            generation: 0,
            label,
            diagram_image: None,
        }));
        let button: Retained<RichCopyButton> = msg_send![
            super(allocated),
            initWithFrame: rect(0., 0., 56., 20.)
        ];
        button.setBordered(false);
        button.setTarget(Some(&button));
        button.setAction(Some(sel!(onCopy:)));
        button.setWantsLayer(true);
        button.style_title(label, false);
        button
    }

    unsafe fn style_title(&self, title: &str, done: bool) {
        let p = crate::theme::palette();
        let ink = if done {
            hex_color(p.css_accent)
        } else {
            hex_color(p.css_copy_ink)
        };
        let attr = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(title),
        );
        let range = NSRange::new(0, attr.length());
        attr.addAttribute_value_range(NSFontAttributeName, &font::weighted(11.0, 0.1), range);
        attr.addAttribute_value_range(NSForegroundColorAttributeName, &ink, range);
        self.setAttributedTitle(&attr);
        if let Some(layer) = self.layer() {
            let bg = NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.78).CGColor();
            let border = hex_color(p.css_copy_border).CGColor();
            let _: () = msg_send![&layer, setBackgroundColor: &*bg];
            let _: () = msg_send![&layer, setBorderColor: &*border];
            let _: () = msg_send![&layer, setBorderWidth: 1.0f64];
            let _: () = msg_send![&layer, setCornerRadius: 5.0f64];
        }
    }

    unsafe fn refresh_theme(&self) {
        let label = self.ivars().borrow().label;
        self.style_title(label, false);
    }
}

struct CodeSegment {
    view: Retained<NSView>,
    lang_label: Retained<NSTextField>,
    copy_btn: Retained<RichCopyButton>,
    scroll: Retained<NSScrollView>,
    text: Retained<NSTextView>,
    byte_start: usize,
    info: String,
    code: String,
    has_lang: bool,
    cached_width: f64,
    cached_height: f64,
}

impl CodeSegment {
    unsafe fn new(byte_start: usize, info: &str, code: &str) -> Self {
        let view = crate::chat_messages::flipped();
        view.setWantsLayer(true);
        let lang_label = text_label("", rect(10., 8., 200., 14.), 11., false);
        lang_label.setFont(Some(&font::weighted(11., 0.25)));
        view.addSubview(&lang_label);

        let copy_btn = RichCopyButton::new_button("복사", info, code);
        view.addSubview(&copy_btn);

        let scroll: Retained<CodeScrollView> = msg_send![
            CodeScrollView::alloc(mtm()),
            initWithFrame: rect(10., 28., 220., 24.)
        ];
        let scroll: Retained<NSScrollView> = Retained::into_super(scroll);
        scroll.setHasHorizontalScroller(true);
        scroll.setHasVerticalScroller(false);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setBorderType(NSBorderType::NoBorder);

        let text = NSTextView::initWithFrame(
            NSTextView::alloc(mtm()),
            rect(0., 0., 220., 20.),
        );
        text.setRichText(true);
        text.setImportsGraphics(false);
        text.setEditable(false);
        text.setSelectable(true);
        text.setDrawsBackground(false);
        text.setAutomaticLinkDetectionEnabled(false);
        text.setAutomaticDataDetectionEnabled(false);
        text.setAutomaticQuoteSubstitutionEnabled(false);
        text.setAutomaticDashSubstitutionEnabled(false);
        text.setAutomaticTextReplacementEnabled(false);
        theme::disable_writing_tools(&text);
        text.setHorizontallyResizable(true);
        text.setVerticallyResizable(true);
        text.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
        text.setTextContainerInset(NSSize::new(0., 0.));
        if let Some(c) = text.textContainer() {
            c.setLineFragmentPadding(0.);
            c.setWidthTracksTextView(false);
            c.setContainerSize(NSSize::new(f64::MAX, f64::MAX));
        }
        scroll.setDocumentView(Some(&text));
        view.addSubview(&scroll);

        let mut seg = Self {
            view,
            lang_label,
            copy_btn,
            scroll,
            text,
            byte_start,
            info: String::new(),
            code: String::new(),
            has_lang: false,
            cached_width: -1.0,
            cached_height: 0.0,
        };
        seg.apply_theme_colors();
        seg.update(info, code);
        seg
    }

    unsafe fn apply_theme_colors(&self) {
        let p = crate::theme::palette();
        if let Some(layer) = self.view.layer() {
            let bg = hex_color(p.css_code_bg).CGColor();
            let _: () = msg_send![&layer, setBackgroundColor: &*bg];
            let _: () = msg_send![&layer, setCornerRadius: 8.0f64];
        }
        self.lang_label.setTextColor(Some(&hex_color(p.css_code_lang)));
        self.copy_btn.refresh_theme();
    }

    unsafe fn update(&mut self, info: &str, code: &str) -> bool {
        if self.info == info && self.code == code {
            return false;
        }
        self.info = info.to_owned();
        self.code = code.to_owned();
        {
            let mut payload = self.copy_btn.ivars().borrow_mut();
            payload.info = info.trim().to_owned();
            payload.code = code.to_owned();
        }
        use crate::editor::code_highlight::{
            canonical_language, effective_language, highlight_code, CODE_LANGUAGES,
        };
        let language = if info.trim().is_empty() {
            effective_language(info, code)
        } else {
            canonical_language(info)
        };
        if language == "text" {
            self.has_lang = false;
            self.lang_label.setHidden(true);
            self.lang_label.setStringValue(&NSString::from_str(""));
        } else {
            self.has_lang = true;
            let name = CODE_LANGUAGES
                .iter()
                .find(|(id, _)| *id == language)
                .map_or(language.as_str(), |(_, title)| *title);
            self.lang_label.setStringValue(&NSString::from_str(name));
            self.lang_label.setHidden(false);
        }

        let p = crate::theme::palette();
        let base_ink = hex_color(p.css_ink);
        let mono = NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0);
        let para = NSMutableParagraphStyle::new();
        para.setLineSpacing(2.5);
        let display_code = code.strip_suffix('\n').unwrap_or(code);
        let ns_code = NSString::from_str(display_code);
        let attr = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &ns_code,
        );
        let full = NSRange::new(0, attr.length());
        attr.beginEditing();
        attr.addAttribute_value_range(NSFontAttributeName, &mono, full);
        attr.addAttribute_value_range(NSForegroundColorAttributeName, &base_ink, full);
        attr.addAttribute_value_range(NSParagraphStyleAttributeName, &para, full);
        for span in highlight_code(info, display_code) {
            let range = utf16_range(display_code, span.bytes);
            if range.location + range.length <= full.length {
                let [r, g, b] = span.rgb;
                let color = NSColor::colorWithSRGBRed_green_blue_alpha(
                    r as f64 / 255.0,
                    g as f64 / 255.0,
                    b as f64 / 255.0,
                    1.0,
                );
                attr.addAttribute_value_range(NSForegroundColorAttributeName, &color, range);
            }
        }
        attr.endEditing();
        if let Some(storage) = self.text.textStorage() {
            storage.beginEditing();
            storage.replaceCharactersInRange_withAttributedString(
                NSRange::new(0, storage.length()),
                &attr,
            );
            storage.endEditing();
        }
        self.cached_width = -1.0;
        true
    }

    unsafe fn layout_for_width(&mut self, width: f64) -> f64 {
        if (self.cached_width - width).abs() < 0.5 && self.cached_height > 0.0 {
            return self.cached_height;
        }
        let inner_w = (width - 20.0).max(20.0);
        let top_pad = if self.has_lang { 26.0 } else { 10.0 };
        let (content_w, content_h) =
            if let (Some(c), Some(l)) = (self.text.textContainer(), self.text.layoutManager()) {
                c.setContainerSize(NSSize::new(f64::MAX, f64::MAX));
                l.ensureLayoutForTextContainer(&c);
                let used = l.usedRectForTextContainer(&c).size;
                (used.width.ceil().max(inner_w), used.height.ceil().max(16.0))
            } else {
                (inner_w, 20.0)
            };
        let needs_hscroll = content_w > inner_w + 1.0;
        let scroller_pad = if needs_hscroll { 12.0 } else { 0.0 };
        let height = (top_pad + content_h + scroller_pad + 10.0).ceil();

        self.lang_label.setFrame(rect(10., 8., (width - 68.).max(40.), 14.));
        let btn_w = (self.copy_btn.intrinsicContentSize().width.ceil() + 14.).max(42.);
        self.copy_btn.setFrame(rect(width - btn_w - 6., 5., btn_w, 20.));
        self.text.setFrame(rect(0., 0., content_w, content_h));
        self.scroll.setFrame(rect(10., top_pad, inner_w, content_h + scroller_pad));
        self.cached_width = width;
        self.cached_height = height;
        height
    }
}

// ============================================================================
// Native DiagramView (NSImageView + 이미지 복사 / 원문 복사 + collapsible 차트 원문)
// ============================================================================

define_class!(
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder))]
    #[name = "StologyDiagramToggleButton"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<Cell<bool>>]
    struct DiagramToggleButton;

    unsafe impl NSObjectProtocol for DiagramToggleButton {}

    impl DiagramToggleButton {
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::pointingHandCursor());
        }

        #[unsafe(method(onToggle:))]
        fn on_toggle(&self, _sender: Option<&AnyObject>) {
            let next = !self.ivars().get();
            self.ivars().set(next);
            notify_relayout();
        }
    }
);

impl DiagramToggleButton {
    unsafe fn new_button(expanded: Rc<Cell<bool>>) -> Retained<DiagramToggleButton> {
        let allocated = DiagramToggleButton::alloc(mtm()).set_ivars(expanded);
        let button: Retained<DiagramToggleButton> = msg_send![
            super(allocated),
            initWithFrame: rect(0., 0., 100., 18.)
        ];
        button.setBordered(false);
        button.setAlignment(NSTextAlignment::Left);
        button.setTarget(Some(&button));
        button.setAction(Some(sel!(onToggle:)));
        button.refresh_label();
        button
    }

    unsafe fn refresh_label(&self) {
        let expanded = self.ivars().get();
        let label = if expanded { "▾ 차트 원문" } else { "▸ 차트 원문" };
        let attr = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(label),
        );
        let range = NSRange::new(0, attr.length());
        attr.addAttribute_value_range(NSFontAttributeName, &font::regular(11.0), range);
        attr.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &hex_color(crate::theme::palette().css_muted),
            range,
        );
        self.setAttributedTitle(&attr);
    }
}

struct DiagramSegment {
    view: Retained<NSView>,
    image_view: Retained<NSImageView>,
    notice: Retained<NSTextField>,
    copy_image_btn: Retained<RichCopyButton>,
    copy_code_btn: Retained<RichCopyButton>,
    toggle_btn: Retained<DiagramToggleButton>,
    source_scroll: Retained<NSScrollView>,
    source_text: Retained<NSTextView>,
    code: String,
    expanded: Rc<Cell<bool>>,
    last_expanded: bool,
    outcome: Option<DiagramOutcome>,
    cached_width: f64,
    cached_height: f64,
}

impl DiagramSegment {
    unsafe fn new(code: &str) -> Self {
        let view = crate::chat_messages::flipped();
        view.setWantsLayer(true);

        let image_view = NSImageView::initWithFrame(
            NSImageView::alloc(mtm()),
            rect(8., 8., 220., 120.),
        );
        image_view.setImageScaling(NSImageScaling::ScaleProportionallyDown);
        image_view.setHidden(true);
        view.addSubview(&image_view);

        let notice = text_label("차트 그리는 중…", rect(8., 10., 220., 18.), 11., false);
        view.addSubview(&notice);

        let copy_image_btn = RichCopyButton::new_button("이미지 복사", "mermaid", code);
        copy_image_btn.setHidden(true);
        view.addSubview(&copy_image_btn);

        let copy_code_btn = RichCopyButton::new_button("원문 복사", "mermaid", code);
        view.addSubview(&copy_code_btn);

        let expanded = Rc::new(Cell::new(false));
        let toggle_btn = DiagramToggleButton::new_button(expanded.clone());
        view.addSubview(&toggle_btn);

        let source_scroll: Retained<CodeScrollView> = msg_send![
            CodeScrollView::alloc(mtm()),
            initWithFrame: rect(8., 40., 220., 40.)
        ];
        let source_scroll: Retained<NSScrollView> = Retained::into_super(source_scroll);
        source_scroll.setHasHorizontalScroller(true);
        source_scroll.setHasVerticalScroller(false);
        source_scroll.setAutohidesScrollers(true);
        source_scroll.setDrawsBackground(false);
        source_scroll.setBorderType(NSBorderType::NoBorder);
        source_scroll.setHidden(true);

        let source_text = NSTextView::initWithFrame(
            NSTextView::alloc(mtm()),
            rect(0., 0., 220., 40.),
        );
        source_text.setRichText(true);
        source_text.setEditable(false);
        source_text.setSelectable(true);
        source_text.setDrawsBackground(false);
        source_text.setAutomaticLinkDetectionEnabled(false);
        source_text.setAutomaticDataDetectionEnabled(false);
        theme::disable_writing_tools(&source_text);
        source_text.setHorizontallyResizable(true);
        source_text.setVerticallyResizable(true);
        source_text.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
        if let Some(c) = source_text.textContainer() {
            c.setLineFragmentPadding(0.);
            c.setWidthTracksTextView(false);
            c.setContainerSize(NSSize::new(f64::MAX, f64::MAX));
        }
        source_scroll.setDocumentView(Some(&source_text));
        view.addSubview(&source_scroll);

        let seg = Self {
            view,
            image_view,
            notice,
            copy_image_btn,
            copy_code_btn,
            toggle_btn,
            source_scroll,
            source_text,
            code: code.to_owned(),
            expanded,
            last_expanded: false,
            outcome: None,
            cached_width: -1.0,
            cached_height: 0.0,
        };
        seg.populate_source();
        seg.apply_theme_colors();
        seg
    }

    unsafe fn populate_source(&self) {
        let mono = NSFont::monospacedSystemFontOfSize_weight(11.5, 0.0);
        let ink = hex_color(crate::theme::palette().css_ink);
        let display = self.code.strip_suffix('\n').unwrap_or(&self.code);
        let attr = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(display),
        );
        let range = NSRange::new(0, attr.length());
        attr.addAttribute_value_range(NSFontAttributeName, &mono, range);
        attr.addAttribute_value_range(NSForegroundColorAttributeName, &ink, range);
        if let Some(storage) = self.source_text.textStorage() {
            storage.beginEditing();
            storage.replaceCharactersInRange_withAttributedString(
                NSRange::new(0, storage.length()),
                &attr,
            );
            storage.endEditing();
        }
    }

    unsafe fn apply_theme_colors(&self) {
        let p = crate::theme::palette();
        if let Some(layer) = self.view.layer() {
            let bg = hex_color(p.css_diagram_bg).CGColor();
            let _: () = msg_send![&layer, setBackgroundColor: &*bg];
            let _: () = msg_send![&layer, setCornerRadius: 8.0f64];
        }
        self.notice.setTextColor(Some(&hex_color(p.css_muted)));
        self.copy_image_btn.refresh_theme();
        self.copy_code_btn.refresh_theme();
        self.toggle_btn.refresh_label();
        self.populate_source();
    }

    unsafe fn sync_from_renderer(
        &mut self,
        diagrams: Option<(&mut DiagramRenderer, Option<&NSView>)>,
        width: f64,
    ) -> bool {
        let mut changed = false;
        let expanded_now = self.expanded.get();
        if expanded_now != self.last_expanded {
            self.last_expanded = expanded_now;
            self.toggle_btn.refresh_label();
            self.source_scroll.setHidden(!expanded_now);
            self.cached_width = -1.0;
            changed = true;
        }
        if let Some((renderer, host)) = diagrams {
            if let Some(outcome) = renderer.lookup(&self.code) {
                let became_ready = match (&self.outcome, &outcome) {
                    (None, _) => true,
                    (Some(DiagramOutcome::Failed), DiagramOutcome::Ready(_)) => true,
                    (Some(DiagramOutcome::Ready(_)), DiagramOutcome::Failed) => true,
                    _ => false,
                };
                if became_ready {
                    match &outcome {
                        DiagramOutcome::Ready(img) => {
                            self.image_view.setImage(Some(img));
                            self.image_view.setHidden(false);
                            self.notice.setHidden(true);
                            self.copy_image_btn.ivars().borrow_mut().diagram_image =
                                Some(img.clone());
                            self.copy_image_btn.setHidden(false);
                        }
                        DiagramOutcome::Failed => {
                            self.image_view.setHidden(true);
                            self.notice
                                .setStringValue(&NSString::from_str("차트를 표시하지 못했어요. 원문을 확인해 주세요."));
                            self.notice.setHidden(false);
                            self.copy_image_btn.setHidden(true);
                            if !self.expanded.get() {
                                self.expanded.set(true);
                                self.last_expanded = true;
                                self.toggle_btn.refresh_label();
                                self.source_scroll.setHidden(false);
                            }
                        }
                    }
                    self.outcome = Some(outcome);
                    self.cached_width = -1.0;
                    changed = true;
                }
            } else {
                renderer.request(host, &self.code, (width - 16.0).max(240.0));
            }
        }
        changed
    }

    unsafe fn layout_for_width(&mut self, width: f64) -> f64 {
        let expanded_now = self.expanded.get();
        if expanded_now != self.last_expanded {
            self.last_expanded = expanded_now;
            self.toggle_btn.refresh_label();
            self.source_scroll.setHidden(!expanded_now);
            self.cached_width = -1.0;
        }
        if (self.cached_width - width).abs() < 0.5 && self.cached_height > 0.0 {
            return self.cached_height;
        }
        let inner_w = (width - 16.0).max(40.0);
        let mut y = 8.0;

        match &self.outcome {
            Some(DiagramOutcome::Ready(img)) => {
                let sz = img.size();
                let (iw, ih) = if sz.width > 0.0 && sz.height > 0.0 {
                    let scale = (inner_w / sz.width).min(1.0);
                    ((sz.width * scale).ceil(), (sz.height * scale).ceil())
                } else {
                    (inner_w, 120.0)
                };
                let ix = 8.0 + ((inner_w - iw) * 0.5).max(0.0);
                self.image_view.setFrame(rect(ix, y, iw, ih));
                y += ih + 8.0;
            }
            _ => {
                self.notice.setFrame(rect(8., y, inner_w, 18.));
                y += 26.0;
            }
        }

        let copy_code_w = (self.copy_code_btn.intrinsicContentSize().width.ceil() + 14.).max(64.);
        let mut right_x = width - 8.0 - copy_code_w;
        self.copy_code_btn.setFrame(rect(right_x, y, copy_code_w, 20.));
        if !self.copy_image_btn.isHidden() {
            let copy_img_w =
                (self.copy_image_btn.intrinsicContentSize().width.ceil() + 14.).max(72.);
            right_x -= copy_img_w + 4.0;
            self.copy_image_btn.setFrame(rect(right_x, y, copy_img_w, 20.));
        }
        self.toggle_btn
            .setFrame(rect(8., y + 1.0, (right_x - 12.).max(60.), 18.));
        y += 24.0;

        if expanded_now {
            let (cw, ch) = if let (Some(c), Some(l)) =
                (self.source_text.textContainer(), self.source_text.layoutManager())
            {
                c.setContainerSize(NSSize::new(f64::MAX, f64::MAX));
                l.ensureLayoutForTextContainer(&c);
                let used = l.usedRectForTextContainer(&c).size;
                (used.width.ceil().max(inner_w), used.height.ceil().max(16.0))
            } else {
                (inner_w, 20.0)
            };
            let scroller_pad = if cw > inner_w + 1.0 { 12.0 } else { 0.0 };
            self.source_text.setFrame(rect(0., 0., cw, ch));
            self.source_scroll
                .setFrame(rect(8., y, inner_w, ch + scroller_pad));
            y += ch + scroller_pad + 4.0;
        }
        y += 4.0;
        self.cached_width = width;
        self.cached_height = y;
        y
    }
}

// ============================================================================
// Markdown -> NSAttributedString Builder (for native AnswerTextView)
// ============================================================================

fn utf16_range(source: &str, bytes: Range<usize>) -> NSRange {
    let start = source[..bytes.start].encode_utf16().count();
    let len = source[bytes.clone()].encode_utf16().count();
    NSRange::new(start, len)
}

#[derive(Clone, Debug)]
struct ListState {
    ordered: bool,
    next_num: u64,
    digits_class: u8,
    indent_step: f64,
}

struct TableState {
    nst: Retained<NSTextTable>,
    alignments: Vec<Alignment>,
    in_head: bool,
    row: isize,
    col: isize,
    cell_emitted: bool,
}

fn is_mermaid_info(info: &str) -> bool {
    info.split_whitespace()
        .next()
        .is_some_and(|v| v.eq_ignore_ascii_case("mermaid"))
}

struct TextSegment {
    view: Retained<AnswerTextView>,
    tail_utf16_start: usize,
    is_first_segment: bool,
    cached_width: f64,
    cached_height: f64,
    cached_ink_width: f64,
    dirty_layout: bool,
}

impl TextSegment {
    unsafe fn new(is_first_segment: bool) -> Self {
        let view = AnswerTextView::new_view();
        Self {
            view,
            tail_utf16_start: 0,
            is_first_segment,
            cached_width: -1.0,
            cached_height: 0.0,
            cached_ink_width: 18.0,
            dirty_layout: true,
        }
    }

    unsafe fn replace_tail(&mut self, tail_attr: &NSAttributedString) {
        self.view.clear_hover();
        let Some(storage) = self.view.textStorage() else {
            return;
        };
        let total = storage.length();
        let start = self.tail_utf16_start.min(total);
        let selection = NSTextInputClient::selectedRange(&**self.view);
        storage.beginEditing();
        storage.replaceCharactersInRange_withAttributedString(
            NSRange::new(start, total - start),
            tail_attr,
        );
        storage.endEditing();
        let new_len = storage.length();
        if selection.location + selection.length <= new_len {
            self.view.setSelectedRange(selection);
        }
        self.dirty_layout = true;
        self.cached_width = -1.0;
    }

    unsafe fn layout_for_width(&mut self, max_width: f64) -> (f64, f64) {
        if !self.dirty_layout && (self.cached_width - max_width).abs() < 0.5 && self.cached_height > 0.0 {
            return (self.cached_ink_width.min(max_width), self.cached_height);
        }
        let (ink_w, h) =
            if let (Some(c), Some(l)) = (self.view.textContainer(), self.view.layoutManager()) {
                c.setContainerSize(NSSize::new(max_width, f64::MAX));
                l.ensureLayoutForTextContainer(&c);
                let used = l.usedRectForTextContainer(&c).size;
                let ink = if self.view.textStorage().is_some_and(|s| s.length() <= 256) {
                    self.view
                        .textStorage()
                        .map(|s| {
                            s.boundingRectWithSize_options(
                                NSSize::new(max_width, f64::MAX),
                                NSStringDrawingOptions::UsesLineFragmentOrigin,
                            )
                            .size
                            .width
                        })
                        .unwrap_or(used.width)
                } else {
                    used.width
                };
                (ink.ceil().clamp(18.0, max_width), used.height.ceil().max(18.0))
            } else {
                (max_width, 24.0)
            };
        self.cached_width = max_width;
        self.cached_ink_width = ink_w;
        self.cached_height = h;
        self.dirty_layout = false;
        (ink_w, h)
    }

    unsafe fn apply_theme(&mut self) {
        self.view.setNeedsDisplay(true);
    }
}

unsafe fn render_markdown_slice(
    slice: &str,
    is_first_block_in_doc: bool,
    append_trailing_newline: bool,
) -> Retained<NSMutableAttributedString> {
    let p = crate::theme::palette();
    let ink_main = hex_color(p.css_ink);
    let ink_muted = hex_color(p.css_muted);
    let ink_accent = hex_color(p.css_accent);
    let inline_code_bg = hex_color(p.css_code_inline_bg);
    let table_border = hex_color(p.css_border);
    let table_head_bg = hex_color(p.css_th_bg);
    let mono_font = NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0);
    let font_manager = MainThreadMarker::new().map(NSFontManager::sharedFontManager);

    let parser = Parser::new_ext(slice, MD_OPTIONS);
    let events = link_bare_urls(TextMergeStream::new(parser));

    let out = NSMutableAttributedString::new();
    out.beginEditing();

    let mut bold = 0usize;
    let mut italic = 0usize;
    let mut strike = 0usize;
    let code_inline = 0usize;
    let mut in_code_block = 0usize;
    let mut quote_depth = 0usize;
    let mut heading: Option<u8> = None;
    let mut link: Option<(bool, String)> = None;
    let mut list_stack: Vec<ListState> = Vec::new();
    let mut pending_item_marker: Option<(String, Option<bool>)> = None;
    let mut table: Option<TableState> = None;
    let mut current_cell_block: Option<Retained<NSTextTableBlock>> = None;
    let mut block_count = if is_first_block_in_doc { 0usize } else { 1usize };
    let mut need_block_sep = false;
    let mut last_was_table = false;
    let mut last_para_style: Option<Retained<NSMutableParagraphStyle>> = None;

    let make_para_style = |heading: Option<u8>,
                           quote_depth: usize,
                           list_stack: &[ListState],
                           is_first: bool,
                           cell: Option<(&Retained<NSTextTableBlock>, Alignment)>|
     -> Retained<NSMutableParagraphStyle> {
        let para = NSMutableParagraphStyle::new();
        if let Some((cell_block, align)) = cell {
            para.setTextBlocks(&NSArray::from_slice(&[cell_block.as_super()]));
            para.setAlignment(match align {
                Alignment::Center => NSTextAlignment::Center,
                Alignment::Right => NSTextAlignment::Right,
                Alignment::Left | Alignment::None => NSTextAlignment::Left,
            });
            para.setLineSpacing(2.5);
            return para;
        }
        if let Some(level) = heading {
            para.setLineSpacing(2.5);
            para.setParagraphSpacingBefore(if is_first { 0.0 } else { 6.0 });
            para.setParagraphSpacing(8.0);
            let _ = level;
        } else if !list_stack.is_empty() {
            para.setLineSpacing(3.5);
            para.setParagraphSpacing(4.0);
            let total_indent: f64 = list_stack.iter().map(|l| l.indent_step).sum();
            let last_step = list_stack.last().map_or(22.0, |l| l.indent_step);
            let first_indent = (total_indent - last_step + 4.0).max(4.0) + quote_depth as f64 * 12.0;
            let head_indent = total_indent + quote_depth as f64 * 12.0;
            para.setFirstLineHeadIndent(first_indent);
            para.setHeadIndent(head_indent);
            let tab = NSTextTab::initWithTextAlignment_location_options(
                NSTextTab::alloc(),
                NSTextAlignment::Left,
                head_indent,
                &NSDictionary::new(),
            );
            para.setTabStops(Some(&NSArray::from_retained_slice(&[tab])));
        } else {
            para.setLineSpacing(3.5);
            para.setParagraphSpacing(10.0);
            if quote_depth > 0 {
                let indent = quote_depth as f64 * 12.0;
                para.setFirstLineHeadIndent(indent);
                para.setHeadIndent(indent);
            }
        }
        para
    };

    let append_with_style = |out: &NSMutableAttributedString,
                             text: &str,
                             bold: usize,
                             italic: usize,
                             strike: usize,
                             code_inline: usize,
                             quote_depth: usize,
                             heading: Option<u8>,
                             link: Option<&(bool, String)>,
                             in_table_head: bool,
                             in_table: bool,
                             para: &NSMutableParagraphStyle| {
        if text.is_empty() {
            return;
        }
        let size = if let Some(lvl) = heading {
            match lvl {
                1 => 20.0,
                2 => 17.0,
                3 => 15.0,
                _ => 13.0,
            }
        } else if in_table {
            12.0
        } else {
            13.0
        };
        let is_bold = bold > 0 || heading.is_some() || in_table_head;
        let mut needs_obliqueness = false;
        let font: Retained<NSFont> = if code_inline > 0 {
            mono_font.clone()
        } else {
            let base = if is_bold {
                font::bold(size)
            } else {
                font::regular(size)
            };
            if italic > 0 {
                if let Some(ref fm) = font_manager {
                    let conv = fm.convertFont_toHaveTrait(&base, NSFontTraitMask::ItalicFontMask);
                    if (fm.traitsOfFont(&conv).0 & NSFontTraitMask::ItalicFontMask.0) != 0 {
                        conv
                    } else {
                        needs_obliqueness = true;
                        base
                    }
                } else {
                    needs_obliqueness = true;
                    base
                }
            } else {
                base
            }
        };
        let color = if link.is_some() {
            &ink_accent
        } else if quote_depth > 0 {
            &ink_muted
        } else {
            &ink_main
        };

        let mut keys: Vec<&NSString> = vec![
            NSFontAttributeName,
            NSForegroundColorAttributeName,
            NSParagraphStyleAttributeName,
        ];
        let mut vals: Vec<&AnyObject> = vec![
            &*font as &AnyObject,
            &**color as &AnyObject,
            &*para as &AnyObject,
        ];
        let one = NSNumber::new_isize(1);
        let obliq = NSNumber::new_f64(0.20);
        let qnum = NSNumber::new_usize(quote_depth);
        let qkey = quote_depth_attr();
        if code_inline > 0 {
            keys.push(NSBackgroundColorAttributeName);
            vals.push(&*inline_code_bg as &AnyObject);
        }
        if strike > 0 {
            keys.push(NSStrikethroughStyleAttributeName);
            vals.push(&*one as &AnyObject);
        }
        if needs_obliqueness {
            keys.push(NSObliquenessAttributeName);
            vals.push(&*obliq as &AnyObject);
        }
        if quote_depth > 0 && !in_table {
            keys.push(&qkey);
            vals.push(&*qnum as &AnyObject);
        }
        let link_ns: Option<Retained<NSString>> = link.and_then(|(is_web, url)| {
            is_web.then(|| NSString::from_str(url))
        });
        if let Some(ref ns_url) = link_ns {
            keys.push(NSLinkAttributeName);
            vals.push(&**ns_url as &AnyObject);
        }
        let dict = NSDictionary::from_slices(&keys, &vals);
        let piece = NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&dict),
        );
        out.appendAttributedString(&piece);
    };

    let flush_sep = |out: &NSMutableAttributedString,
                     need_sep: &mut bool,
                     last_para: &Option<Retained<NSMutableParagraphStyle>>| {
        if *need_sep && out.length() > 0 {
            let mut keys: Vec<&NSString> = vec![NSFontAttributeName];
            let f = font::regular(13.0);
            let mut vals: Vec<&AnyObject> = vec![&*f as &AnyObject];
            if let Some(p) = last_para {
                keys.push(NSParagraphStyleAttributeName);
                vals.push(&**p as &AnyObject);
            }
            let dict = NSDictionary::from_slices(&keys, &vals);
            let nl = NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str("\n"),
                Some(&dict),
            );
            out.appendAttributedString(&nl);
        }
        *need_sep = false;
    };

    let mut idx = 0usize;
    while idx < events.len() {
        let ev = &events[idx];
        match ev {
            Event::Html(s) | Event::InlineHtml(s) => {
                if let Some((marker, checked)) = pending_item_marker.take() {
                    let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                    let marker_color = match checked {
                        Some(true) => &ink_accent,
                        Some(false) => &ink_muted,
                        None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                    };
                    let f = font::regular(13.0);
                    let qnum = NSNumber::new_usize(quote_depth);
                    let qkey = quote_depth_attr();
                    let mut keys: Vec<&NSString> = vec![NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName];
                    let mut vals: Vec<&AnyObject> = vec![&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject];
                    if quote_depth > 0 { keys.push(&qkey); vals.push(&*qnum as &AnyObject); }
                    let piece = NSAttributedString::initWithString_attributes(
                        NSAttributedString::alloc(),
                        &NSString::from_str(&format!("{marker}\t")),
                        Some(&NSDictionary::from_slices(&keys, &vals)),
                    );
                    out.appendAttributedString(&piece);
                    last_para_style = Some(para);
                    block_count += 1;
                }
                let cell = current_cell_block.as_ref().zip(
                    table.as_ref().map(|t| t.alignments.get(t.col as usize).copied().unwrap_or(Alignment::None)),
                );
                let para = make_para_style(heading, quote_depth, &list_stack, block_count == 0, cell);
                if table.is_none() {
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                }
                append_with_style(
                    &out,
                    s,
                    bold,
                    italic,
                    strike,
                    code_inline,
                    quote_depth,
                    heading,
                    link.as_ref(),
                    table.as_ref().is_some_and(|t| t.in_head),
                    table.is_some(),
                    &para,
                );
                if let Some(t) = table.as_mut() {
                    t.cell_emitted = true;
                }
                last_para_style = Some(para);
            }
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    if pending_item_marker.is_none() && table.is_none() {
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                    }
                    last_was_table = false;
                }
                Tag::Heading { level, .. } => {
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                    heading = Some(match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    });
                    last_was_table = false;
                }
                Tag::BlockQuote(_) => {
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                    quote_depth += 1;
                    last_was_table = false;
                }
                Tag::List(start_opt) => {
                    if let Some((marker, checked)) = pending_item_marker.take() {
                        let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                        let marker_color = match checked {
                            Some(true) => &ink_accent,
                            Some(false) => &ink_muted,
                            None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                        };
                        let f = font::regular(13.0);
                        let piece = NSAttributedString::initWithString_attributes(
                            NSAttributedString::alloc(),
                            &NSString::from_str(&format!("{marker}\t")),
                            Some(&NSDictionary::from_slices(
                                &[NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName],
                                &[&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject],
                            )),
                        );
                        out.appendAttributedString(&piece);
                        last_para_style = Some(para);
                        need_block_sep = true;
                        block_count += 1;
                    } else {
                        if out.length() > 0 {
                            need_block_sep = true;
                        }
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                    }
                    let (ordered, next_num, digits_class, indent_step) = match start_opt {
                        Some(start) => {
                            let (mut d, mut items) = (0usize, 0u64);
                            for e in &events[idx + 1..] {
                                match e {
                                    Event::Start(Tag::List(_)) => d += 1,
                                    Event::End(TagEnd::List(_)) if d == 0 => break,
                                    Event::End(TagEnd::List(_)) => d -= 1,
                                    Event::Start(Tag::Item) if d == 0 => items += 1,
                                    _ => {}
                                }
                            }
                            let last = start.saturating_add(items.saturating_sub(1));
                            let (dc, step) = match last {
                                0..=9 => (1u8, 22.0),
                                10..=99 => (2u8, 30.0),
                                _ => (3u8, 38.0),
                            };
                            (true, *start, dc, step)
                        }
                        None => (false, 0, 1, 22.0),
                    };
                    list_stack.push(ListState {
                        ordered,
                        next_num,
                        digits_class,
                        indent_step,
                    });
                    last_was_table = false;
                }
                Tag::Item => {
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                    let depth = list_stack.len();
                    let marker = if let Some(top) = list_stack.last_mut() {
                        if top.ordered {
                            let n = top.next_num;
                            top.next_num += 1;
                            let _ = top.digits_class;
                            format!("{n}.")
                        } else if depth % 2 == 1 {
                            "•".to_owned()
                        } else {
                            "◦".to_owned()
                        }
                    } else {
                        "•".to_owned()
                    };
                    pending_item_marker = Some((marker, None));
                }
                Tag::Strong => bold += 1,
                Tag::Emphasis => italic += 1,
                Tag::Strikethrough => strike += 1,
                Tag::Link { link_type, dest_url, .. } => {
                    if let Some((marker, checked)) = pending_item_marker.take() {
                        let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                        let marker_color = match checked {
                            Some(true) => &ink_accent,
                            Some(false) => &ink_muted,
                            None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                        };
                        let f = font::regular(13.0);
                        let piece = NSAttributedString::initWithString_attributes(
                            NSAttributedString::alloc(),
                            &NSString::from_str(&format!("{marker}\t")),
                            Some(&NSDictionary::from_slices(
                                &[NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName],
                                &[&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject],
                            )),
                        );
                        out.appendAttributedString(&piece);
                        last_para_style = Some(para);
                        block_count += 1;
                    }
                    let is_web = web_link(dest_url);
                    let url_str = dest_url.to_string();
                    if !matches!(link_type, LinkType::Autolink | LinkType::Email) {
                        let cell = current_cell_block.as_ref().zip(
                            table.as_ref().map(|t| t.alignments.get(t.col as usize).copied().unwrap_or(Alignment::None)),
                        );
                        let para = make_para_style(heading, quote_depth, &list_stack, block_count == 0, cell);
                        if table.is_none() {
                            flush_sep(&out, &mut need_block_sep, &last_para_style);
                        }
                        let prefix = format!("{url_str} · ");
                        let link_tuple = (is_web, url_str.clone());
                        append_with_style(
                            &out,
                            &prefix,
                            bold,
                            italic,
                            strike,
                            code_inline,
                            quote_depth,
                            heading,
                            Some(&link_tuple),
                            table.as_ref().is_some_and(|t| t.in_head),
                            table.is_some(),
                            &para,
                        );
                        if let Some(t) = table.as_mut() {
                            t.cell_emitted = true;
                        }
                        last_para_style = Some(para);
                    }
                    link = Some((is_web, url_str));
                }
                Tag::Table(alignments) => {
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                    let nst = NSTextTable::new();
                    nst.setNumberOfColumns(alignments.len().max(1));
                    nst.setCollapsesBorders(true);
                    nst.setLayoutAlgorithm(NSTextTableLayoutAlgorithm::AutomaticLayoutAlgorithm);
                    nst.setContentWidth_type(100.0, NSTextBlockValueType::PercentageValueType);
                    table = Some(TableState {
                        nst,
                        alignments: alignments.clone(),
                        in_head: false,
                        row: 0,
                        col: 0,
                        cell_emitted: false,
                    });
                    last_was_table = true;
                }
                Tag::TableHead => {
                    if let Some(t) = table.as_mut() {
                        t.in_head = true;
                        t.col = 0;
                    }
                }
                Tag::TableRow => {
                    if let Some(t) = table.as_mut() {
                        t.col = 0;
                    }
                }
                Tag::TableCell => {
                    if let Some(t) = table.as_mut() {
                        let block = NSTextTableBlock::initWithTable_startingRow_rowSpan_startingColumn_columnSpan(
                            NSTextTableBlock::alloc(),
                            &t.nst,
                            t.row,
                            1,
                            t.col,
                            1,
                        );
                        block.setWidth_type_forLayer(
                            1.0,
                            NSTextBlockValueType::AbsoluteValueType,
                            NSTextBlockLayer::Border,
                        );
                        block.setWidth_type_forLayer(
                            6.0,
                            NSTextBlockValueType::AbsoluteValueType,
                            NSTextBlockLayer::Padding,
                        );
                        block.setBorderColor(Some(&table_border));
                        if t.in_head {
                            block.setBackgroundColor(Some(&table_head_bg));
                        }
                        current_cell_block = Some(block);
                        t.cell_emitted = false;
                    }
                }
                Tag::Image { .. } => {}
                Tag::CodeBlock(_) => {
                    if let Some((marker, checked)) = pending_item_marker.take() {
                        let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                        let marker_color = match checked {
                            Some(true) => &ink_accent,
                            Some(false) => &ink_muted,
                            None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                        };
                        let f = font::regular(13.0);
                        let qnum = NSNumber::new_usize(quote_depth);
                        let qkey = quote_depth_attr();
                        let mut keys: Vec<&NSString> = vec![NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName];
                        let mut vals: Vec<&AnyObject> = vec![&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject];
                        if quote_depth > 0 { keys.push(&qkey); vals.push(&*qnum as &AnyObject); }
                        let piece = NSAttributedString::initWithString_attributes(
                            NSAttributedString::alloc(),
                            &NSString::from_str(&format!("{marker}\t")),
                            Some(&NSDictionary::from_slices(&keys, &vals)),
                        );
                        out.appendAttributedString(&piece);
                        last_para_style = Some(para);
                        block_count += 1;
                    } else if table.is_none() {
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                    }
                    in_code_block += 1;
                    last_was_table = false;
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    if let Some((marker, checked)) = pending_item_marker.take() {
                        let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                        let marker_color = match checked {
                            Some(true) => &ink_accent,
                            Some(false) => &ink_muted,
                            None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                        };
                        let f = font::regular(13.0);
                        let piece = NSAttributedString::initWithString_attributes(
                            NSAttributedString::alloc(),
                            &NSString::from_str(&format!("{marker}\t")),
                            Some(&NSDictionary::from_slices(
                                &[NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName],
                                &[&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject],
                            )),
                        );
                        out.appendAttributedString(&piece);
                        last_para_style = Some(para);
                    }
                    need_block_sep = true;
                    block_count += 1;
                }
                TagEnd::Heading(_) => {
                    heading = None;
                    need_block_sep = true;
                    block_count += 1;
                }
                TagEnd::BlockQuote(_) => {
                    quote_depth = quote_depth.saturating_sub(1);
                    need_block_sep = true;
                    block_count += 1;
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                    need_block_sep = true;
                    block_count += 1;
                }
                TagEnd::Item => {
                    if let Some((marker, checked)) = pending_item_marker.take() {
                        let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                        flush_sep(&out, &mut need_block_sep, &last_para_style);
                        let marker_color = match checked {
                            Some(true) => &ink_accent,
                            Some(false) => &ink_muted,
                            None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                        };
                        let f = font::regular(13.0);
                        let piece = NSAttributedString::initWithString_attributes(
                            NSAttributedString::alloc(),
                            &NSString::from_str(&format!("{marker}\t")),
                            Some(&NSDictionary::from_slices(
                                &[NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName],
                                &[&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject],
                            )),
                        );
                        out.appendAttributedString(&piece);
                        last_para_style = Some(para);
                    }
                    need_block_sep = true;
                    block_count += 1;
                }
                TagEnd::Strong => bold = bold.saturating_sub(1),
                TagEnd::Emphasis => italic = italic.saturating_sub(1),
                TagEnd::Strikethrough => strike = strike.saturating_sub(1),
                TagEnd::Link => link = None,
                TagEnd::CodeBlock => {
                    in_code_block = in_code_block.saturating_sub(1);
                    need_block_sep = true;
                    block_count += 1;
                }
                TagEnd::Table => {
                    table = None;
                    current_cell_block = None;
                    need_block_sep = false;
                    block_count += 1;
                }
                TagEnd::TableHead => {
                    if let Some(t) = table.as_mut() {
                        t.in_head = false;
                        t.row += 1;
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = table.as_mut() {
                        t.row += 1;
                    }
                }
                TagEnd::TableCell => {
                    if let (Some(t), Some(block)) = (table.as_mut(), current_cell_block.take()) {
                        let align = t.alignments.get(t.col as usize).copied().unwrap_or(Alignment::None);
                        let para = make_para_style(None, 0, &[], false, Some((&block, align)));
                        let cell_end = if t.cell_emitted { "\n" } else { " \n" };
                        append_with_style(
                            &out,
                            cell_end,
                            bold,
                            italic,
                            strike,
                            0,
                            0,
                            None,
                            None,
                            t.in_head,
                            true,
                            &para,
                        );
                        last_para_style = Some(para);
                        t.col += 1;
                    }
                }
                _ => {}
            },
            Event::TaskListMarker(checked) => {
                if let Some((marker, flag)) = pending_item_marker.as_mut() {
                    *marker = if *checked { "☑" } else { "☐" }.to_owned();
                    *flag = Some(*checked);
                }
            }
            Event::Text(text) => {
                if let Some((marker, checked)) = pending_item_marker.take() {
                    let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                    let marker_color = match checked {
                        Some(true) => &ink_accent,
                        Some(false) => &ink_muted,
                        None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                    };
                    let f = font::regular(13.0);
                    let qnum = NSNumber::new_usize(quote_depth);
                    let qkey = quote_depth_attr();
                    let mut keys: Vec<&NSString> = vec![NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName];
                    let mut vals: Vec<&AnyObject> = vec![&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject];
                    if quote_depth > 0 { keys.push(&qkey); vals.push(&*qnum as &AnyObject); }
                    let piece = NSAttributedString::initWithString_attributes(
                        NSAttributedString::alloc(),
                        &NSString::from_str(&format!("{marker}\t")),
                        Some(&NSDictionary::from_slices(&keys, &vals)),
                    );
                    out.appendAttributedString(&piece);
                    last_para_style = Some(para);
                    block_count += 1;
                }
                let cell = current_cell_block.as_ref().zip(
                    table.as_ref().map(|t| t.alignments.get(t.col as usize).copied().unwrap_or(Alignment::None)),
                );
                let para = make_para_style(heading, quote_depth, &list_stack, block_count == 0, cell);
                if table.is_none() {
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                }
                let effective_text = if in_code_block > 0
                    && matches!(events.get(idx + 1), Some(Event::End(TagEnd::CodeBlock)))
                {
                    text.strip_suffix('\n').unwrap_or(text.as_ref())
                } else {
                    text.as_ref()
                };
                append_with_style(
                    &out,
                    effective_text,
                    bold,
                    italic,
                    strike,
                    code_inline + in_code_block,
                    quote_depth,
                    heading,
                    if in_code_block > 0 { None } else { link.as_ref() },
                    table.as_ref().is_some_and(|t| t.in_head),
                    table.is_some(),
                    &para,
                );
                if let Some(t) = table.as_mut() {
                    t.cell_emitted = true;
                }
                last_para_style = Some(para);
            }
            Event::Code(text) => {
                if let Some((marker, checked)) = pending_item_marker.take() {
                    let para = make_para_style(None, quote_depth, &list_stack, block_count == 0, None);
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                    let marker_color = match checked {
                        Some(true) => &ink_accent,
                        Some(false) => &ink_muted,
                        None => if quote_depth > 0 { &ink_muted } else { &ink_main },
                    };
                    let f = font::regular(13.0);
                    let piece = NSAttributedString::initWithString_attributes(
                        NSAttributedString::alloc(),
                        &NSString::from_str(&format!("{marker}\t")),
                        Some(&NSDictionary::from_slices(
                            &[NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName],
                            &[&*f as &AnyObject, &**marker_color as &AnyObject, &*para as &AnyObject],
                        )),
                    );
                    out.appendAttributedString(&piece);
                    last_para_style = Some(para);
                    block_count += 1;
                }
                let cell = current_cell_block.as_ref().zip(
                    table.as_ref().map(|t| t.alignments.get(t.col as usize).copied().unwrap_or(Alignment::None)),
                );
                let para = make_para_style(heading, quote_depth, &list_stack, block_count == 0, cell);
                if table.is_none() {
                    flush_sep(&out, &mut need_block_sep, &last_para_style);
                }
                append_with_style(
                    &out,
                    text,
                    bold,
                    italic,
                    strike,
                    code_inline + 1,
                    quote_depth,
                    heading,
                    link.as_ref(),
                    table.as_ref().is_some_and(|t| t.in_head),
                    table.is_some(),
                    &para,
                );
                if let Some(t) = table.as_mut() {
                    t.cell_emitted = true;
                }
                last_para_style = Some(para);
            }
            Event::SoftBreak => {
                let cell = current_cell_block.as_ref().zip(
                    table.as_ref().map(|t| t.alignments.get(t.col as usize).copied().unwrap_or(Alignment::None)),
                );
                let para = make_para_style(heading, quote_depth, &list_stack, block_count == 0, cell);
                append_with_style(
                    &out,
                    " ",
                    bold,
                    italic,
                    strike,
                    code_inline,
                    quote_depth,
                    heading,
                    link.as_ref(),
                    table.as_ref().is_some_and(|t| t.in_head),
                    table.is_some(),
                    &para,
                );
            }
            Event::HardBreak => {
                let cell = current_cell_block.as_ref().zip(
                    table.as_ref().map(|t| t.alignments.get(t.col as usize).copied().unwrap_or(Alignment::None)),
                );
                let para = make_para_style(heading, quote_depth, &list_stack, block_count == 0, cell);
                append_with_style(
                    &out,
                    "\n",
                    bold,
                    italic,
                    strike,
                    code_inline,
                    quote_depth,
                    heading,
                    link.as_ref(),
                    table.as_ref().is_some_and(|t| t.in_head),
                    table.is_some(),
                    &para,
                );
            }
            Event::Rule => {
                flush_sep(&out, &mut need_block_sep, &last_para_style);
                let para = NSMutableParagraphStyle::new();
                para.setParagraphSpacingBefore(if block_count == 0 { 0.0 } else { 4.0 });
                para.setParagraphSpacing(6.0);
                let f = font::regular(10.0);
                let yes = NSNumber::new_bool(true);
                let rkey = rule_attr();
                let piece = NSAttributedString::initWithString_attributes(
                    NSAttributedString::alloc(),
                    &NSString::from_str(" "),
                    Some(&NSDictionary::from_slices(
                        &[NSFontAttributeName, NSParagraphStyleAttributeName, &*rkey],
                        &[&*f as &AnyObject, &*para as &AnyObject, &*yes as &AnyObject],
                    )),
                );
                out.appendAttributedString(&piece);
                last_para_style = Some(para);
                need_block_sep = true;
                block_count += 1;
                last_was_table = false;
            }
            _ => {}
        }
        idx += 1;
    }

    if append_trailing_newline && !last_was_table && out.length() > 0 {
        let mut keys: Vec<&NSString> = vec![NSFontAttributeName];
        let f = font::regular(13.0);
        let mut vals: Vec<&AnyObject> = vec![&*f as &AnyObject];
        if let Some(p) = &last_para_style {
            keys.push(NSParagraphStyleAttributeName);
            vals.push(&**p as &AnyObject);
        }
        let nl = NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str("\n"),
            Some(&NSDictionary::from_slices(&keys, &vals)),
        );
        out.appendAttributedString(&nl);
    }

    out.endEditing();
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TopBlockTag {
    Paragraph,
    Table,
    Code,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TopBlockKind {
    Text,
    Code { info: String, code: String },
}

struct TopBlock {
    range: Range<usize>,
    kind: TopBlockKind,
    tag: TopBlockTag,
}

fn parse_top_blocks(slice: &str) -> Vec<TopBlock> {
    MARKDOWN_TAIL_PARSE_COUNT.fetch_add(1, Ordering::Relaxed);
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut cur_start = 0usize;
    let mut cur_tag = TopBlockTag::Other;
    let mut cur_code: Option<(String, String)> = None;

    for (event, bytes) in Parser::new_ext(slice, MD_OPTIONS).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    cur_start = bytes.start;
                    match tag {
                        Tag::CodeBlock(kind) => {
                            cur_tag = TopBlockTag::Code;
                            if matches!(kind, CodeBlockKind::Indented) {
                                cur_start = line_start(slice, bytes.start);
                            }
                            let info = match kind {
                                CodeBlockKind::Fenced(info) => info.into_string(),
                                CodeBlockKind::Indented => String::new(),
                            };
                            cur_code = Some((info, String::new()));
                        }
                        Tag::Paragraph => {
                            cur_tag = TopBlockTag::Paragraph;
                            cur_code = None;
                        }
                        Tag::Table(_) => {
                            cur_tag = TopBlockTag::Table;
                            cur_code = None;
                        }
                        _ => {
                            cur_tag = TopBlockTag::Other;
                            cur_code = None;
                        }
                    }
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let kind = match cur_code.take() {
                        Some((info, code)) => TopBlockKind::Code { info, code },
                        None => TopBlockKind::Text,
                    };
                    blocks.push(TopBlock {
                        range: cur_start..bytes.end,
                        kind,
                        tag: cur_tag.clone(),
                    });
                }
            }
            Event::Text(text) if cur_code.is_some() => {
                cur_code.as_mut().unwrap().1.push_str(&text);
            }
            Event::Rule | Event::Html(_) | Event::InlineHtml(_) if depth == 0 => {
                blocks.push(TopBlock {
                    range: bytes,
                    kind: TopBlockKind::Text,
                    tag: TopBlockTag::Other,
                });
            }
            _ => {}
        }
    }
    blocks
}

fn line_start(s: &str, byte_idx: usize) -> usize {
    let idx = byte_idx.min(s.len());
    s[..idx].rfind('\n').map_or(0, |nl| nl + 1)
}

fn has_blank_line_between(tail: &str, prev_end: usize, next_start: usize) -> bool {
    if next_start <= prev_end {
        return false;
    }
    let scan_from = if prev_end > 0 && tail.as_bytes().get(prev_end - 1) == Some(&b'\n') {
        prev_end - 1
    } else {
        prev_end
    };
    let gap = &tail[scan_from..next_start.min(tail.len())];
    gap.bytes().filter(|&b| b == b'\n').count() >= 2
}

fn table_terminated(tail: &str, blocks: &[TopBlock], idx: usize) -> bool {
    if idx + 1 >= blocks.len() {
        return false;
    }
    if has_blank_line_between(tail, blocks[idx].range.end, blocks[idx + 1].range.start) {
        return true;
    }
    blocks[idx + 1..]
        .iter()
        .any(|b| !matches!(b.tag, TopBlockTag::Paragraph))
}

fn is_partial_opening_fence(tail: &str, block_start: usize) -> bool {
    let line = &tail[line_start(tail, block_start)..];
    if line.contains('\n') {
        return false;
    }
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return false;
    }
    let rest = &line[spaces..];
    !rest.is_empty()
        && rest.len() <= 2
        && (rest.bytes().all(|b| b == b'`') || rest.bytes().all(|b| b == b'~'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum IncrementalOp<'a> {
    AppendText {
        slice: &'a str,
        is_followed_by_text: bool,
    },
    CommitCode {
        byte_start: usize,
        info: String,
        code: String,
    },
    SetTailText {
        slice: &'a str,
    },
    SetTailCode {
        byte_start: usize,
        info: String,
        code: String,
    },
    ClearTailText,
}

struct IncrementalPlan<'a> {
    new_committed_bytes: usize,
    ops: Vec<IncrementalOp<'a>>,
}

fn plan_incremental<'a>(body: &'a str, committed_bytes: usize, finished: bool) -> IncrementalPlan<'a> {
    let tail = &body[committed_bytes..];
    let blocks = parse_top_blocks(tail);
    if blocks.is_empty() {
        return IncrementalPlan {
            new_committed_bytes: committed_bytes,
            ops: vec![IncrementalOp::ClearTailText],
        };
    }

    let mut commit_count = blocks.len().saturating_sub(1);
    if !finished {
        for k in 0..commit_count {
            if matches!(blocks[k].tag, TopBlockTag::Table) && !table_terminated(tail, &blocks, k) {
                commit_count = k;
                break;
            }
        }
        if commit_count > 0 {
            let last = &blocks[blocks.len() - 1];
            if matches!(last.tag, TopBlockTag::Paragraph)
                && is_partial_opening_fence(tail, last.range.start)
                && commit_count == blocks.len() - 1
                && matches!(blocks[commit_count - 1].kind, TopBlockKind::Text)
            {
                commit_count -= 1;
            }
        }
    }

    let mut ops = Vec::new();
    let mut new_committed_bytes = committed_bytes;
    let mut i = 0usize;
    while i < commit_count {
        match &blocks[i].kind {
            TopBlockKind::Text => {
                let start = blocks[i].range.start;
                let mut j = i + 1;
                while j < commit_count && matches!(blocks[j].kind, TopBlockKind::Text) {
                    j += 1;
                }
                let slice_end = blocks[j - 1].range.end;
                let is_followed_by_text = matches!(blocks[j].kind, TopBlockKind::Text);
                ops.push(IncrementalOp::AppendText {
                    slice: &tail[start..slice_end],
                    is_followed_by_text,
                });
                new_committed_bytes = committed_bytes + line_start(tail, blocks[j].range.start);
                i = j;
            }
            TopBlockKind::Code { info, code } => {
                ops.push(IncrementalOp::CommitCode {
                    byte_start: committed_bytes + blocks[i].range.start,
                    info: info.clone(),
                    code: code.clone(),
                });
                new_committed_bytes = committed_bytes + line_start(tail, blocks[i + 1].range.start);
                i += 1;
            }
        }
    }

    let tail_block = &blocks[commit_count];
    match &tail_block.kind {
        TopBlockKind::Text => {
            ops.push(IncrementalOp::SetTailText {
                slice: &tail[tail_block.range.start..],
            });
        }
        TopBlockKind::Code { info, code } => {
            ops.push(IncrementalOp::SetTailCode {
                byte_start: committed_bytes + tail_block.range.start,
                info: info.clone(),
                code: code.clone(),
            });
        }
    }

    IncrementalPlan {
        new_committed_bytes,
        ops,
    }
}

enum Segment {
    Text(TextSegment),
    Code(CodeSegment),
    Diagram(DiagramSegment),
}

pub struct RichText {
    pub view: Retained<NSView>,
    pub height: f64,
    pub ready: bool,
    last_body: String,
    last_finished: bool,
    committed_bytes: usize,
    segments: Vec<Segment>,
    max_width: f64,
    intrinsic_width: f64,
    needs_relayout: bool,
}

impl RichText {
    pub unsafe fn new() -> Self {
        let view = crate::chat_messages::flipped();
        Self {
            view,
            height: 24.0,
            ready: true,
            last_body: String::new(),
            last_finished: false,
            committed_bytes: 0,
            segments: Vec::new(),
            max_width: 300.0,
            intrinsic_width: 300.0,
            needs_relayout: false,
        }
    }

    pub unsafe fn apply_theme(
        &mut self,
        mut diagrams: Option<(&mut DiagramRenderer, Option<&NSView>)>,
    ) {
        for seg in &mut self.segments {
            match seg {
                Segment::Text(t) => t.apply_theme(),
                Segment::Code(c) => c.apply_theme_colors(),
                Segment::Diagram(d) => d.apply_theme_colors(),
            }
        }
        if !self.last_body.is_empty() {
            let body = self.last_body.clone();
            let finished = self.last_finished;
            self.rebuild_all(&body, finished, diagrams.as_mut().map(|(r, h)| (&mut **r, *h)));
            self.relayout_segments(self.max_width);
        }
    }

    pub unsafe fn update(&mut self, body: &str, finished: bool) -> bool {
        self.update_with(body, finished, None, self.max_width)
    }

    pub unsafe fn update_with(
        &mut self,
        body: &str,
        finished: bool,
        mut diagrams: Option<(&mut DiagramRenderer, Option<&NSView>)>,
        max_width: f64,
    ) -> bool {
        let width_changed = (self.max_width - max_width).abs() >= 0.5;
        self.max_width = max_width;

        if self.last_body == body && self.last_finished == finished {
            let mut diag_changed = false;
            if finished {
                if let Some((renderer, host)) = diagrams.as_mut() {
                    for seg in &mut self.segments {
                        if let Segment::Diagram(d) = seg {
                            diag_changed |= d.sync_from_renderer(Some((&mut **renderer, *host)), max_width);
                        }
                    }
                } else {
                    for seg in &mut self.segments {
                        if let Segment::Diagram(d) = seg {
                            diag_changed |= d.sync_from_renderer(None, max_width);
                        }
                    }
                }
            }
            if diag_changed || width_changed || self.needs_relayout {
                return self.relayout_segments(max_width) || diag_changed;
            }
            return false;
        }

        if body.is_empty() {
            self.clear_segments();
            self.last_body.clear();
            self.last_finished = finished;
            self.committed_bytes = 0;
            let changed = (self.height - 24.0).abs() > 0.5;
            self.height = 24.0;
            self.intrinsic_width = 32.0;
            return changed;
        }

        let can_incremental = !self.segments.is_empty()
            && self.committed_bytes <= body.len()
            && self.last_body.len() >= self.committed_bytes
            && body.starts_with(&self.last_body[..self.committed_bytes])
            && !(finished && !self.last_finished && self.has_streaming_mermaid());

        if can_incremental {
            self.update_incremental(body, finished, diagrams, max_width);
        } else {
            self.rebuild_all(body, finished, diagrams);
        }

        self.last_body = body.to_owned();
        self.last_finished = finished;
        self.relayout_segments(max_width);
        true
    }

    fn has_streaming_mermaid(&self) -> bool {
        self.segments.iter().any(|seg| matches!(seg, Segment::Code(c) if is_mermaid_info(&c.info)))
    }

    pub unsafe fn poll_diagrams(&mut self, renderer: &mut DiagramRenderer, host: Option<&NSView>) -> bool {
        let mut changed = false;
        for seg in &mut self.segments {
            if let Segment::Diagram(d) = seg {
                changed |= d.sync_from_renderer(Some((renderer, host)), self.max_width);
            }
        }
        if changed || self.needs_relayout {
            self.relayout_segments(self.max_width);
            return true;
        }
        false
    }

    pub fn intrinsic_width(&self) -> f64 {
        self.intrinsic_width
    }

    pub unsafe fn relayout_for_width(&mut self, max_width: f64) -> bool {
        self.max_width = max_width;
        self.relayout_segments(max_width)
    }

    unsafe fn clear_segments(&mut self) {
        for seg in self.segments.drain(..) {
            match seg {
                Segment::Text(t) => t.view.removeFromSuperview(),
                Segment::Code(c) => c.view.removeFromSuperview(),
                Segment::Diagram(d) => d.view.removeFromSuperview(),
            }
        }
    }

    unsafe fn push_text_segment(&mut self) -> &mut TextSegment {
        let is_first = self.segments.is_empty();
        let seg = TextSegment::new(is_first);
        self.view.addSubview(&seg.view);
        self.segments.push(Segment::Text(seg));
        match self.segments.last_mut().unwrap() {
            Segment::Text(t) => t,
            _ => unreachable!(),
        }
    }

    unsafe fn ensure_tail_text_segment(&mut self) -> &mut TextSegment {
        if !matches!(self.segments.last(), Some(Segment::Text(_))) {
            return self.push_text_segment();
        }
        match self.segments.last_mut().unwrap() {
            Segment::Text(t) => t,
            _ => unreachable!(),
        }
    }

    unsafe fn remove_empty_tail_text_segment(&mut self) {
        if let Some(Segment::Text(t)) = self.segments.last() {
            if t.tail_utf16_start == 0
                && t.view.textStorage().is_none_or(|s| s.length() == 0)
            {
                if let Some(Segment::Text(t)) = self.segments.pop() {
                    t.view.removeFromSuperview();
                }
            }
        }
    }

    unsafe fn rebuild_all(
        &mut self,
        body: &str,
        finished: bool,
        mut diagrams: Option<(&mut DiagramRenderer, Option<&NSView>)>,
    ) {
        self.clear_segments();
        self.committed_bytes = 0;
        self.update_incremental(body, finished, diagrams.as_mut().map(|(r, h)| (&mut **r, *h)), self.max_width);
    }

    unsafe fn apply_code_segment(
        &mut self,
        block_abs_start: usize,
        info: &str,
        code: &str,
        finished: bool,
        diagrams: &mut Option<(&mut DiagramRenderer, Option<&NSView>)>,
        max_width: f64,
    ) {
        if let Some(Segment::Text(t)) = self.segments.last_mut() {
            let empty = NSAttributedString::new();
            t.replace_tail(&empty);
        }
        self.remove_empty_tail_text_segment();

        if finished && is_mermaid_info(info) {
            if let Some(Segment::Code(c)) = self.segments.last() {
                if c.byte_start == block_abs_start {
                    if let Some(Segment::Code(c)) = self.segments.pop() {
                        c.view.removeFromSuperview();
                    }
                }
            }
            let mut diag = DiagramSegment::new(code);
            self.view.addSubview(&diag.view);
            if let Some((renderer, host)) = diagrams.as_mut() {
                diag.sync_from_renderer(Some((&mut **renderer, *host)), max_width);
            }
            self.segments.push(Segment::Diagram(diag));
        } else {
            let reuse = matches!(
                self.segments.last(),
                Some(Segment::Code(c)) if c.byte_start == block_abs_start
            );
            if reuse {
                if let Some(Segment::Code(c)) = self.segments.last_mut() {
                    c.update(info, code);
                }
            } else {
                let c = CodeSegment::new(block_abs_start, info, code);
                self.view.addSubview(&c.view);
                self.segments.push(Segment::Code(c));
            }
        }
    }

    unsafe fn update_incremental(
        &mut self,
        body: &str,
        finished: bool,
        mut diagrams: Option<(&mut DiagramRenderer, Option<&NSView>)>,
        max_width: f64,
    ) {
        let plan = plan_incremental(body, self.committed_bytes, finished);
        let new_committed_bytes = plan.new_committed_bytes;
        for op in plan.ops {
            match op {
                IncrementalOp::ClearTailText => {
                    if let Some(Segment::Text(t)) = self.segments.last_mut() {
                        let empty = NSAttributedString::new();
                        t.replace_tail(&empty);
                    }
                    self.remove_empty_tail_text_segment();
                }
                IncrementalOp::AppendText {
                    slice,
                    is_followed_by_text,
                } => {
                    let is_new_seg = !matches!(self.segments.last(), Some(Segment::Text(_)));
                    let t = self.ensure_tail_text_segment();
                    let attr = render_markdown_slice(
                        slice,
                        is_new_seg && t.tail_utf16_start == 0,
                        is_followed_by_text,
                    );
                    t.replace_tail(&attr);
                    t.tail_utf16_start += attr.length();
                }
                IncrementalOp::CommitCode {
                    byte_start,
                    info,
                    code,
                }
                | IncrementalOp::SetTailCode {
                    byte_start,
                    info,
                    code,
                } => {
                    self.apply_code_segment(
                        byte_start,
                        &info,
                        &code,
                        finished,
                        &mut diagrams,
                        max_width,
                    );
                }
                IncrementalOp::SetTailText { slice } => {
                    let t = self.ensure_tail_text_segment();
                    let is_first = t.tail_utf16_start == 0 && t.is_first_segment;
                    let attr = render_markdown_slice(slice, is_first, false);
                    t.replace_tail(&attr);
                }
            }
        }
        self.committed_bytes = new_committed_bytes;
    }

    unsafe fn relayout_segments(&mut self, max_width: f64) -> bool {
        self.needs_relayout = false;
        let max_w = max_width.max(60.0);
        let mut y = 0.0;
        let mut max_ink = 18.0_f64;
        let count = self.segments.len();
        for (idx, seg) in self.segments.iter_mut().enumerate() {
            if idx > 0 {
                y += 10.0;
            }
            match seg {
                Segment::Text(t) => {
                    let (ink_w, h) = t.layout_for_width(max_w);
                    let w = if count == 1 { ink_w } else { max_w };
                    max_ink = max_ink.max(w);
                    t.view.setFrame(rect(0., y, w + 1.0, h));
                    y += h;
                }
                Segment::Code(c) => {
                    let h = c.layout_for_width(max_w);
                    max_ink = max_w;
                    c.view.setFrame(rect(0., y, max_w, h));
                    y += h;
                }
                Segment::Diagram(d) => {
                    let h = d.layout_for_width(max_w);
                    max_ink = max_w;
                    d.view.setFrame(rect(0., y, max_w, h));
                    y += h;
                }
            }
        }
        let new_h = y.ceil().max(18.0);
        let new_w = max_ink.clamp(18.0, max_w);
        let changed = (new_h - self.height).abs() > 0.5 || (new_w - self.intrinsic_width).abs() > 0.5;
        self.height = new_h;
        self.intrinsic_width = new_w;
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

    #[derive(Debug, PartialEq, Eq)]
    enum SimSegment {
        Text {
            text: String,
            font_runs: Vec<(usize, usize, i64)>,
            links: Vec<(String, String)>,
            table_cell_paragraphs: usize,
        },
        Code {
            byte_start: usize,
            info: String,
            code: String,
        },
    }

    struct SimTextBuf {
        storage: Retained<NSMutableAttributedString>,
        tail_utf16_start: usize,
        is_first_segment: bool,
    }

    enum SimEntry {
        Text(SimTextBuf),
        Code {
            byte_start: usize,
            info: String,
            code: String,
        },
    }

    unsafe fn inspect_attr_string(
        attr: &NSAttributedString,
    ) -> (String, Vec<(usize, usize, i64)>, Vec<(String, String)>, usize) {
        let s = attr.string().to_string();
        let len = attr.length();
        let mut font_runs = Vec::new();
        let mut idx = 0usize;
        while idx < len {
            let mut eff = NSRange::new(0, 0);
            let font_obj: Option<Retained<NSFont>> = msg_send![
                attr,
                attribute: NSFontAttributeName,
                atIndex: idx,
                longestEffectiveRange: &mut eff,
                inRange: NSRange::new(0, len)
            ];
            let sz = font_obj.map_or(0, |f| (f.pointSize() * 10.0).round() as i64);
            font_runs.push((eff.location, eff.length, sz));
            let next = eff.location + eff.length;
            idx = if next > idx { next } else { idx + 1 };
        }

        let mut links = Vec::new();
        let full_ns = attr.string();
        let mut idx = 0usize;
        while idx < len {
            let mut eff = NSRange::new(0, 0);
            let val: Option<Retained<AnyObject>> = msg_send![
                attr,
                attribute: NSLinkAttributeName,
                atIndex: idx,
                longestEffectiveRange: &mut eff,
                inRange: NSRange::new(0, len)
            ];
            if let Some(v) = val {
                let sub: Retained<NSString> = msg_send![&*full_ns, substringWithRange: eff];
                let url = v
                    .downcast_ref::<NSString>()
                    .map(|u| u.to_string())
                    .or_else(|| {
                        v.downcast_ref::<NSURL>()
                            .and_then(|u| u.absoluteString())
                            .map(|u| u.to_string())
                    })
                    .unwrap_or_default();
                links.push((sub.to_string(), url));
            }
            let next = eff.location + eff.length;
            idx = if next > idx { next } else { idx + 1 };
        }

        let mut table_cell_paragraphs = 0usize;
        let mut idx = 0usize;
        while idx < len {
            let mut eff = NSRange::new(0, 0);
            let pstyle: Option<Retained<NSParagraphStyle>> = msg_send![
                attr,
                attribute: NSParagraphStyleAttributeName,
                atIndex: idx,
                longestEffectiveRange: &mut eff,
                inRange: NSRange::new(0, len)
            ];
            if let Some(ps) = pstyle {
                if !ps.textBlocks().is_empty() {
                    table_cell_paragraphs += 1;
                }
            }
            let next = eff.location + eff.length;
            idx = if next > idx { next } else { idx + 1 };
        }

        (s, font_runs, links, table_cell_paragraphs)
    }

    unsafe fn simulate_native_stream(chunks: &[&str], finish_at_end: bool) -> Vec<SimSegment> {
        let mut body = String::new();
        let mut last_body = String::new();
        let mut last_finished = false;
        let mut committed_bytes = 0usize;
        let mut entries: Vec<SimEntry> = Vec::new();

        for (step, chunk) in chunks.iter().enumerate() {
            body.push_str(chunk);
            let finished = finish_at_end && step + 1 == chunks.len();
            if body.is_empty() {
                entries.clear();
                committed_bytes = 0;
                last_body.clear();
                last_finished = finished;
                continue;
            }
            let has_streaming_mermaid = entries
                .iter()
                .any(|e| matches!(e, SimEntry::Code { info, .. } if is_mermaid_info(info)));
            let can_inc = !entries.is_empty()
                && committed_bytes <= body.len()
                && last_body.len() >= committed_bytes
                && body.starts_with(&last_body[..committed_bytes])
                && !(finished && !last_finished && has_streaming_mermaid);
            if !can_inc {
                entries.clear();
                committed_bytes = 0;
            }

            let plan = plan_incremental(&body, committed_bytes, finished);
            let new_committed = plan.new_committed_bytes;
            for op in plan.ops {
                match op {
                    IncrementalOp::ClearTailText => {
                        if let Some(SimEntry::Text(t)) = entries.last_mut() {
                            let start = t.tail_utf16_start.min(t.storage.length());
                            let total = t.storage.length();
                            let empty = NSAttributedString::new();
                            t.storage.replaceCharactersInRange_withAttributedString(
                                NSRange::new(start, total - start),
                                &empty,
                            );
                        }
                        if matches!(
                            entries.last(),
                            Some(SimEntry::Text(t)) if t.tail_utf16_start == 0 && t.storage.length() == 0
                        ) {
                            entries.pop();
                        }
                    }
                    IncrementalOp::AppendText {
                        slice,
                        is_followed_by_text,
                    } => {
                        let is_new = !matches!(entries.last(), Some(SimEntry::Text(_)));
                        if is_new {
                            let is_first = entries.is_empty();
                            entries.push(SimEntry::Text(SimTextBuf {
                                storage: NSMutableAttributedString::new(),
                                tail_utf16_start: 0,
                                is_first_segment: is_first,
                            }));
                        }
                        let Some(SimEntry::Text(t)) = entries.last_mut() else {
                            unreachable!();
                        };
                        let attr = render_markdown_slice(
                            slice,
                            is_new && t.tail_utf16_start == 0,
                            is_followed_by_text,
                        );
                        let start = t.tail_utf16_start.min(t.storage.length());
                        let total = t.storage.length();
                        t.storage.replaceCharactersInRange_withAttributedString(
                            NSRange::new(start, total - start),
                            &attr,
                        );
                        t.tail_utf16_start += attr.length();
                    }
                    IncrementalOp::CommitCode {
                        byte_start,
                        info,
                        code,
                    }
                    | IncrementalOp::SetTailCode {
                        byte_start,
                        info,
                        code,
                    } => {
                        if let Some(SimEntry::Text(t)) = entries.last_mut() {
                            let start = t.tail_utf16_start.min(t.storage.length());
                            let total = t.storage.length();
                            let empty = NSAttributedString::new();
                            t.storage.replaceCharactersInRange_withAttributedString(
                                NSRange::new(start, total - start),
                                &empty,
                            );
                        }
                        if matches!(
                            entries.last(),
                            Some(SimEntry::Text(t)) if t.tail_utf16_start == 0 && t.storage.length() == 0
                        ) {
                            entries.pop();
                        }
                        match entries.last_mut() {
                            Some(SimEntry::Code {
                                byte_start: bs,
                                info: cur_info,
                                code: cur_code,
                            }) if *bs == byte_start => {
                                *cur_info = info;
                                *cur_code = code;
                            }
                            _ => entries.push(SimEntry::Code {
                                byte_start,
                                info,
                                code,
                            }),
                        }
                    }
                    IncrementalOp::SetTailText { slice } => {
                        if !matches!(entries.last(), Some(SimEntry::Text(_))) {
                            let is_first = entries.is_empty();
                            entries.push(SimEntry::Text(SimTextBuf {
                                storage: NSMutableAttributedString::new(),
                                tail_utf16_start: 0,
                                is_first_segment: is_first,
                            }));
                        }
                        let Some(SimEntry::Text(t)) = entries.last_mut() else {
                            unreachable!();
                        };
                        let is_first = t.tail_utf16_start == 0 && t.is_first_segment;
                        let attr = render_markdown_slice(slice, is_first, false);
                        let start = t.tail_utf16_start.min(t.storage.length());
                        let total = t.storage.length();
                        t.storage.replaceCharactersInRange_withAttributedString(
                            NSRange::new(start, total - start),
                            &attr,
                        );
                    }
                }
            }
            committed_bytes = new_committed;
            last_body = body.clone();
            last_finished = finished;
        }

        entries
            .into_iter()
            .map(|e| match e {
                SimEntry::Text(t) => {
                    let (text, font_runs, links, table_cell_paragraphs) =
                        inspect_attr_string(&t.storage);
                    SimSegment::Text {
                        text,
                        font_runs,
                        links,
                        table_cell_paragraphs,
                    }
                }
                SimEntry::Code {
                    byte_start,
                    info,
                    code,
                } => SimSegment::Code {
                    byte_start,
                    info,
                    code,
                },
            })
            .collect()
    }

    #[test]
    fn char_by_char_table_streaming_matches_fresh() {
        unsafe {
            let table_only = "| 항목 | 값 |\n|---|---|\n| 가 | 1 |\n| 나 | 2 |";
            let chars: Vec<String> = table_only.chars().map(|c| c.to_string()).collect();
            let refs: Vec<&str> = chars.iter().map(String::as_str).collect();
            let streamed = simulate_native_stream(&refs, true);
            let fresh = simulate_native_stream(&[table_only], true);
            assert_eq!(streamed, fresh);
            assert_eq!(streamed.len(), 1);
            match &streamed[0] {
                SimSegment::Text {
                    text,
                    table_cell_paragraphs,
                    ..
                } => {
                    assert_eq!(text, "항목\n값\n가\n1\n나\n2\n");
                    assert_eq!(*table_cell_paragraphs, 6);
                }
                other => panic!("expected Text segment, got {other:?}"),
            }

            let mixed = "## 제목 🎉\n\n- 첫째\n- 둘째\n\n|항목|값|\n|-|-|\n|가|1|\n|나|2|\n\n```rust\nlet x = 1;\n```\n\n끝.";
            let mchars: Vec<String> = mixed.chars().map(|c| c.to_string()).collect();
            let mrefs: Vec<&str> = mchars.iter().map(String::as_str).collect();
            let mstreamed = simulate_native_stream(&mrefs, true);
            let mfresh = simulate_native_stream(&[mixed], true);
            assert_eq!(mstreamed, mfresh);
        }
    }

    #[test]
    fn indented_code_blocks_do_not_linkify_bare_urls() {
        unsafe {
            let top_indented = "    https://example.com\n    http://localhost:3000\n";
            let blocks = parse_top_blocks(top_indented);
            assert_eq!(blocks.len(), 1);
            assert!(matches!(blocks[0].kind, TopBlockKind::Code { .. }));
            let segs = simulate_native_stream(&[top_indented], true);
            assert_eq!(
                segs,
                vec![SimSegment::Code {
                    byte_start: 0,
                    info: String::new(),
                    code: "https://example.com\nhttp://localhost:3000\n".into(),
                }]
            );

            // Even if rendered directly via render_markdown_slice (or nested inside blockquote/list),
            // bare URLs inside CodeBlockKind::Indented or nested fenced code never receive NSLinkAttributeName.
            for md in [
                top_indented,
                ">     https://example.com\n",
                "- item\n\n      https://example.com\n",
                "> ```\n> https://example.com\n> ```\n",
            ] {
                let attr = render_markdown_slice(md, true, false);
                let (_text, _fonts, links, _cells) = inspect_attr_string(&attr);
                assert!(links.is_empty(), "expected no links in {md:?}, got {links:?}");
            }

            let mixed = "참고: https://outer.example\n\n    https://inner.example\n";
            let chars: Vec<String> = mixed.chars().map(|c| c.to_string()).collect();
            let refs: Vec<&str> = chars.iter().map(String::as_str).collect();
            let streamed = simulate_native_stream(&refs, true);
            let fresh = simulate_native_stream(&[mixed], true);
            assert_eq!(streamed, fresh);
            assert_eq!(streamed.len(), 2);
            match &streamed[0] {
                SimSegment::Text { links, .. } => {
                    assert_eq!(
                        links,
                        &vec![("https://outer.example".into(), "https://outer.example".into())]
                    );
                }
                other => panic!("expected Text segment, got {other:?}"),
            }
        }
    }

    #[test]
    fn partial_opening_fence_streaming_matches_fresh() {
        unsafe {
            let chunks = ["# Heading\n\n``", "`rust\nlet a = 1;\n```"];
            let full = "# Heading\n\n```rust\nlet a = 1;\n```";
            let streamed = simulate_native_stream(&chunks, true);
            let fresh = simulate_native_stream(&[full], true);
            assert_eq!(streamed, fresh);
            assert_eq!(streamed.len(), 2);
            match &streamed[0] {
                SimSegment::Text { text, font_runs, .. } => {
                    assert_eq!(text, "Heading");
                    assert_eq!(font_runs, &vec![(0, 7, 200)]);
                }
                other => panic!("expected Text segment, got {other:?}"),
            }

            // Char-by-char over heading + fence + tilde fence also matches fresh.
            let tilde_full = "# 제목\n\n~~~python\nprint(1)\n~~~\n";
            let tchars: Vec<String> = tilde_full.chars().map(|c| c.to_string()).collect();
            let trefs: Vec<&str> = tchars.iter().map(String::as_str).collect();
            assert_eq!(
                simulate_native_stream(&trefs, true),
                simulate_native_stream(&[tilde_full], true)
            );

            // Non-fence continuation after partial backticks still keeps the separator newline.
            let non_fence_chunks = ["# Heading\n\n``", "code``"];
            let non_fence_full = "# Heading\n\n``code``";
            assert_eq!(
                simulate_native_stream(&non_fence_chunks, true),
                simulate_native_stream(&[non_fence_full], true)
            );
        }
    }
}
