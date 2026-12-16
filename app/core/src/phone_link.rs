//! `--phone-link`: takes photos from a phone on the same Wi-Fi for the note
//! being written.
//!
//! The app starts this process when the writer asks for a phone photo and
//! ends it by closing its stdin. It serves one page and takes one kind of
//! upload over plain HTTP, on the Mac's local address only, and never reads
//! the data folder: a photo is written to a temporary file and its path is
//! printed for the app, which stores it the way a pasted picture is stored.
//!
//! stdout, one JSON object a line:
//!   `{"event":"ready","url":…}`, `{"event":"connected"}`,
//!   `{"event":"image","id":N,"path":…}`, `{"event":"closed","reason":…}`
//! stdin, one JSON object a line:
//!   `{"op":"ack","id":N,"ok":bool,"error":…}`, `{"op":"close"}`
//!
//! Only requests that carry the session's token are answered, and only from
//! the first phone that showed it. The traffic is not encrypted: a local
//! address cannot have a certificate a phone would trust.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// The same limit a pasted picture has.
pub const MAX_PHOTO_BYTES: usize = 20 * 1024 * 1024;
const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the phone waits to hear that the photo is in the note. After
/// that it is told the photo is waiting on the Mac, which is what happens
/// while a syllable is being composed.
const ACK_TIMEOUT: Duration = Duration::from_secs(20);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const PAGE: &str = include_str!("phone_link.html");

struct Session {
    token: String,
    dir: PathBuf,
    /// The first phone that showed the token. No other address is served.
    phone: Mutex<Option<IpAddr>>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, mpsc::Sender<Result<(), String>>>>,
    used: Mutex<Instant>,
    open: AtomicUsize,
}

fn say(event: Value) {
    println!("{event}");
}

fn finish(session: &Session, reason: &str) -> ! {
    let _ = std::fs::remove_dir_all(&session.dir);
    say(json!({"event":"closed","reason":reason}));
    std::process::exit(0);
}

/// The Mac's address on the local network: the IPv4 address of a running
/// Wi-Fi or Ethernet interface, a private one first. VPN tunnels and sharing
/// bridges are not where a phone on the same Wi-Fi can reach it.
fn local_address() -> Option<Ipv4Addr> {
    let mut found: Vec<(bool, String, Ipv4Addr)> = Vec::new();
    unsafe {
        let mut list = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return None;
        }
        let mut cursor = list;
        while !cursor.is_null() {
            let interface = &*cursor;
            cursor = interface.ifa_next;
            if interface.ifa_addr.is_null() || (*interface.ifa_addr).sa_family as i32 != libc::AF_INET {
                continue;
            }
            let flags = interface.ifa_flags as i32;
            if flags & libc::IFF_UP == 0
                || flags & libc::IFF_RUNNING == 0
                || flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) != 0
            {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(interface.ifa_name).to_string_lossy().into_owned();
            let address = &*(interface.ifa_addr as *const libc::sockaddr_in);
            let ip = Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr));
            // Some campus networks hand out public addresses on Wi-Fi.
            if name.starts_with("en") && !ip.is_link_local() && !ip.is_unspecified() {
                found.push((!ip.is_private(), name, ip));
            }
        }
        libc::freeifaddrs(list);
    }
    found.sort();
    found.first().map(|(_, _, ip)| *ip)
}

pub fn serve(args: &[String]) -> Result<()> {
    let bind = match args.iter().position(|a| a == "--bind").and_then(|i| args.get(i + 1)) {
        Some(ip) => ip.parse::<Ipv4Addr>().context("잘못된 주소")?,
        None => local_address().context("Wi-Fi에 연결한 뒤 다시 시도해 주세요")?,
    };
    let listener = TcpListener::bind(SocketAddr::from((bind, 0)))
        .context("휴대폰 연결을 준비하지 못했습니다")?;
    let port = listener.local_addr()?.port();
    let session = Arc::new(Session {
        token: uuid::Uuid::new_v4().simple().to_string(),
        dir: tempfile::Builder::new().prefix("stology-phone-").tempdir()?.keep(),
        phone: Mutex::new(None),
        next: AtomicU64::new(1),
        waiting: Mutex::new(HashMap::new()),
        used: Mutex::new(Instant::now()),
        open: AtomicUsize::new(0),
    });
    say(json!({"event":"ready","url":format!("http://{bind}:{port}/{}", session.token)}));

    // The app closes stdin to end the session, on purpose or by dying.
    let commands = session.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let Ok(command) = serde_json::from_str::<Value>(&line) else { continue };
            match command["op"].as_str() {
                Some("ack") => {
                    let Some(id) = command["id"].as_u64() else { continue };
                    if let Some(reply) = commands.waiting.lock().unwrap().remove(&id) {
                        let _ = reply.send(if command["ok"] == true {
                            Ok(())
                        } else {
                            Err(command["error"].as_str().unwrap_or("노트에 넣지 못했습니다").to_owned())
                        });
                    }
                }
                Some("close") => break,
                _ => {}
            }
        }
        finish(&commands, "closed");
    });
    let idle = session.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        if idle.used.lock().unwrap().elapsed() > IDLE_TIMEOUT {
            finish(&idle, "idle");
        }
    });

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if session.open.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
            session.open.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let session = session.clone();
        std::thread::spawn(move || {
            let _ = answer(stream, &session);
            session.open.fetch_sub(1, Ordering::AcqRel);
        });
    }
    Ok(())
}

struct Request {
    method: String,
    path: String,
    length: Option<usize>,
    /// What was read past the head.
    body: Vec<u8>,
}

fn read_head(stream: &mut TcpStream) -> Result<Request> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        if bytes.len() > MAX_HEAD_BYTES {
            bail!("head too large");
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            bail!("closed");
        }
        bytes.extend_from_slice(&chunk[..read]);
    };
    let head = std::str::from_utf8(&bytes[..end]).context("head")?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_owned();
    let target = first.next().context("target")?;
    let path = target.split(['?', '#']).next().unwrap_or("").to_owned();
    let mut length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse::<usize>().context("length")?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            bail!("chunked bodies are not taken");
        }
    }
    Ok(Request { method, path, length, body: bytes[end + 4..].to_vec() })
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

fn respond_json(stream: &mut TcpStream, status: &str, body: Value) -> Result<()> {
    respond(stream, status, "application/json; charset=utf-8", body.to_string().as_bytes())
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

fn answer(mut stream: TcpStream, session: &Session) -> Result<()> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    let peer = stream.peer_addr()?.ip();
    let request = read_head(&mut stream)?;
    let page = format!("/{}", session.token);
    let photo = format!("/{}/photo", session.token);
    let upload = same(&request.path, &photo);
    if !upload && !same(&request.path, &page) {
        // Nothing here says that a session exists.
        return respond(&mut stream, "404 Not Found", "text/plain", b"");
    }
    {
        let mut phone = session.phone.lock().unwrap();
        match *phone {
            None => {
                *phone = Some(peer);
                say(json!({"event":"connected"}));
            }
            Some(first) if first != peer => {
                drop(phone);
                return respond(
                    &mut stream,
                    "403 Forbidden",
                    "text/plain; charset=utf-8",
                    "이미 다른 휴대폰이 연결되어 있습니다. Mac에서 다시 시작해 주세요.".as_bytes(),
                );
            }
            Some(_) => {}
        }
    }
    *session.used.lock().unwrap() = Instant::now();
    match (request.method.as_str(), upload) {
        ("GET", false) => respond(&mut stream, "200 OK", "text/html; charset=utf-8", PAGE.as_bytes()),
        ("POST", true) => take_photo(stream, request, session),
        _ => respond(&mut stream, "405 Method Not Allowed", "text/plain", b""),
    }
}

fn take_photo(mut stream: TcpStream, request: Request, session: &Session) -> Result<()> {
    let Some(length) = request.length else {
        return respond_json(&mut stream, "411 Length Required", json!({"ok":false,"error":"사진을 읽지 못했습니다"}));
    };
    if length == 0 {
        return respond_json(&mut stream, "400 Bad Request", json!({"ok":false,"error":"빈 사진입니다"}));
    }
    if length > MAX_PHOTO_BYTES {
        return respond_json(
            &mut stream,
            "413 Payload Too Large",
            json!({"ok":false,"error":"사진은 20 MiB 이하만 보낼 수 있습니다"}),
        );
    }
    let mut bytes = request.body;
    bytes.truncate(length);
    let had = bytes.len();
    bytes.resize(length, 0);
    stream.read_exact(&mut bytes[had..])?;
    let id = session.next.fetch_add(1, Ordering::AcqRel);
    let path = session.dir.join(format!("{id}.photo"));
    std::fs::write(&path, &bytes)?;
    drop(bytes);
    let (reply, answered) = mpsc::channel();
    session.waiting.lock().unwrap().insert(id, reply);
    say(json!({"event":"image","id":id,"path":path}));
    let body = match answered.recv_timeout(ACK_TIMEOUT) {
        Ok(Ok(())) => json!({"ok":true}),
        Ok(Err(error)) => json!({"ok":false,"error":error}),
        // The app still holds the photo and puts it in when it can.
        Err(_) => json!({"ok":true,"pending":true}),
    };
    session.waiting.lock().unwrap().remove(&id);
    *session.used.lock().unwrap() = Instant::now();
    respond_json(&mut stream, "200 OK", body)
}
