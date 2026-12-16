//! Drives `stology-core --phone-link` over real sockets on the loopback
//! address. It proves the token gate, the upload limits, the wait for the
//! app's answer, and that the process ends with its stdin. It does not prove
//! that a phone on Wi-Fi reaches the Mac, or that a second device is refused:
//! every loopback client has the same address.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, Command, Stdio};

struct Link {
    child: Child,
    input: Option<ChildStdin>,
    events: BufReader<std::process::ChildStdout>,
    address: String,
    token: String,
}

impl Link {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_stology-core"))
            .args(["--phone-link", "--bind", "127.0.0.1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let mut events = BufReader::new(child.stdout.take().unwrap());
        let ready = event(&mut events);
        assert_eq!(ready["event"], "ready");
        let url = ready["url"].as_str().unwrap().strip_prefix("http://").unwrap().to_owned();
        let (address, token) = url.split_once('/').unwrap();
        assert_eq!(token.len(), 32);
        Self { child, input, events, address: address.to_owned(), token: token.to_owned() }
    }
    fn request(&self, head: &str, body: &[u8]) -> (String, String) {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(body).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (head.lines().next().unwrap().to_owned(), body.to_owned())
    }
    fn tell(&mut self, command: Value) {
        writeln!(self.input.as_mut().unwrap(), "{command}").unwrap();
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.wait();
    }
}

fn event(events: &mut impl BufRead) -> Value {
    let mut line = String::new();
    events.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn only_the_token_opens_the_page() {
    let mut link = Link::start();
    for path in ["/", "/favicon.ico", "/00000000000000000000000000000000", &format!("/{}x", link.token)] {
        let (status, body) = link.request(&format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n"), b"");
        assert_eq!(status, "HTTP/1.1 404 Not Found", "{path}");
        assert!(body.is_empty());
    }
    let (status, body) = link.request(&format!("GET /{} HTTP/1.1\r\nHost: x\r\n\r\n", link.token), b"");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(body.contains("Stology") && body.contains("capture=\"environment\""));
    assert!(!body.contains(&link.token), "the page does not repeat the token");
    assert_eq!(event(&mut link.events)["event"], "connected");
    let (status, _) = link.request(&format!("POST /{} HTTP/1.1\r\nContent-Length: 0\r\n\r\n", link.token), b"");
    assert_eq!(status, "HTTP/1.1 405 Method Not Allowed");
}

#[test]
fn a_photo_waits_for_the_note_and_reports_what_happened() {
    let mut link = Link::start();
    let photo: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
    for (ack, expected) in [
        (json!({"ok":true}), json!({"ok":true})),
        (json!({"ok":false,"error":"노트를 열어 주세요"}), json!({"ok":false,"error":"노트를 열어 주세요"})),
    ] {
        let head = format!("POST /{}/photo HTTP/1.1\r\nContent-Length: {}\r\n\r\n", link.token, photo.len());
        let mut stream = TcpStream::connect(&link.address).unwrap();
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(&photo).unwrap();
        let mut seen = event(&mut link.events);
        if seen["event"] == "connected" {
            seen = event(&mut link.events);
        }
        assert_eq!(seen["event"], "image");
        assert_eq!(std::fs::read(seen["path"].as_str().unwrap()).unwrap(), photo);
        let mut command = ack.clone();
        command["op"] = json!("ack");
        command["id"] = seen["id"].clone();
        link.tell(command);
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 OK"));
        let body: Value = serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, expected);
    }
}

#[test]
fn uploads_outside_the_limits_are_refused_unread() {
    let link = Link::start();
    let path = format!("/{}/photo", link.token);
    let (status, _) = link.request(&format!("POST {path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n", 20 * 1024 * 1024 + 1), b"");
    assert_eq!(status, "HTTP/1.1 413 Payload Too Large");
    let (status, _) = link.request(&format!("POST {path} HTTP/1.1\r\n\r\n"), b"");
    assert_eq!(status, "HTTP/1.1 411 Length Required");
    let (status, _) = link.request(&format!("POST {path} HTTP/1.1\r\nContent-Length: 0\r\n\r\n"), b"");
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let (status, _) = link.request(&format!("POST /wrong/photo HTTP/1.1\r\nContent-Length: 3\r\n\r\n"), b"abc");
    assert_eq!(status, "HTTP/1.1 404 Not Found");
}

#[test]
fn closing_stdin_ends_the_session_and_removes_its_files() {
    let mut link = Link::start();
    let head = format!("POST /{}/photo HTTP/1.1\r\nContent-Length: 3\r\n\r\n", link.token);
    let mut stream = TcpStream::connect(&link.address).unwrap();
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(b"abc").unwrap();
    assert_eq!(event(&mut link.events)["event"], "connected");
    let image = event(&mut link.events);
    let path = std::path::PathBuf::from(image["path"].as_str().unwrap());
    assert!(path.exists());
    link.input.take();
    assert_eq!(event(&mut link.events)["event"], "closed");
    assert!(link.child.wait().unwrap().success());
    assert!(!path.parent().unwrap().exists());
    assert!(TcpStream::connect(&link.address).is_err());
}
