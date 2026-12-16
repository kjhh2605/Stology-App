//! Reader for the binary PowerPoint 97–2003 format (`.ppt`, [MS-PPT]).
//! It yields what the PPTX extractor yields: slides in presentation order with
//! their text, speaker notes and embedded PNG/JPEG images. Every offset and
//! length comes from an untrusted file, so all reads are bounds-checked.
use anyhow::{anyhow, bail, Context, Result};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const MAX_STREAM: u64 = 100 * 1024 * 1024;
const MAX_DEPTH: usize = 32;
const UNSUPPORTED: &str = "PowerPoint 97–2003 형식이 아니거나 손상된 PPT입니다. PPTX나 PDF로 저장한 뒤 가져와 주세요.";
const ENCRYPTED_TOKEN: u32 = 0xF3D1_C4DF;

// Record types.
const DOCUMENT: u16 = 0x03E8;
const SLIDE: u16 = 0x03EE;
const SLIDE_ATOM: u16 = 0x03EF;
const NOTES: u16 = 0x03F0;
const SLIDE_PERSIST: u16 = 0x03F3;
const DRAWING_GROUP: u16 = 0x040B;
const DRAWING: u16 = 0x040C;
const OUTLINE_TEXT_REF: u16 = 0x0F9E;
const TEXT_HEADER: u16 = 0x0F9F;
const TEXT_CHARS: u16 = 0x0FA0;
const TEXT_BYTES: u16 = 0x0FA8;
const SLIDE_LIST: u16 = 0x0FF0;
const USER_EDIT: u16 = 0x0FF5;
const PERSIST_DIRECTORY: u16 = 0x1772;
const BLIP_STORE: u16 = 0xF001;
const BLIP_ENTRY: u16 = 0xF007;
const SHAPE_OPTIONS: u16 = 0xF00B;
const CLIENT_TEXTBOX: u16 = 0xF00D;
const PICTURE_PROPERTY: u16 = 0x0104;

pub(crate) struct Image {
    /// `None` when the picture is in a format the analysis cannot read (WMF, EMF, …).
    pub(crate) data: Option<(&'static str, &'static str, Vec<u8>)>,
}
pub(crate) struct Slide {
    pub(crate) text: String,
    pub(crate) images: Vec<Image>,
}

/// Whether the file is an OLE container rather than, say, a renamed PPTX.
pub(crate) fn is_binary(path: &Path) -> Result<bool> {
    let mut magic = Vec::new();
    fs::File::open(path)?.take(8).read_to_end(&mut magic)?;
    Ok(magic == [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
}
pub(crate) fn slide_count(path: &Path) -> Result<usize> {
    let deck = Deck::open(path)?;
    Ok(entries(deck.document()?, 0).len())
}
pub(crate) fn read(path: &Path, max_slides: usize) -> Result<Vec<Slide>> {
    let mut deck = Deck::open(path)?;
    let pictures = std::mem::take(&mut deck.pictures);
    let document = deck.document()?;
    let slides = entries(document, 0);
    if slides.len() > max_slides {
        bail!("PPT는 최대 {max_slides}개 슬라이드까지 지원합니다.");
    }
    let notes: HashMap<u32, u32> = entries(document, 2).into_iter().map(|e| (e.id, e.persist)).collect();
    let store = blip_store(document);
    slides
        .iter()
        .map(|entry| {
            let slide = deck
                .object(entry.persist, SLIDE)
                .context("PPT 슬라이드가 손상되었습니다.")?;
            let mut found = Content::default();
            for drawing in children(slide).filter(|r| r.kind == DRAWING) {
                collect(drawing, &entry.texts, &mut found, 0);
            }
            // Outline text whose shape is missing is still part of the slide.
            for (i, text) in entry.texts.iter().enumerate() {
                if !found.outline.contains(&i) {
                    found.texts.push(text.clone());
                }
            }
            let mut text = joined(&found.texts);
            let notes_id = children(slide)
                .find(|r| r.kind == SLIDE_ATOM)
                .and_then(|r| u32_at(r.body, 16))
                .unwrap_or(0);
            if let Some(page) = notes.get(&notes_id).and_then(|p| deck.object(*p, NOTES)) {
                let mut found = Content::default();
                for drawing in children(page).filter(|r| r.kind == DRAWING) {
                    collect(drawing, &[], &mut found, 0);
                }
                let notes = joined(&found.texts);
                if !notes.is_empty() {
                    text.push_str("\n발표자 노트:\n");
                    text.push_str(&notes);
                }
            }
            let mut seen = HashSet::new();
            let images = found
                .pictures
                .iter()
                .filter(|index| seen.insert(**index))
                .filter_map(|index| store.get((*index as usize).checked_sub(1)?))
                .map(|entry| Image { data: picture(entry, &pictures) })
                .collect();
            Ok(Slide { text, images })
        })
        .collect()
}

struct Deck {
    stream: Vec<u8>,
    pictures: Vec<u8>,
    /// Persist object id → offset in `stream`, newest edit first.
    offsets: HashMap<u32, usize>,
    document_id: u32,
}
impl Deck {
    fn open(path: &Path) -> Result<Self> {
        let mut file = cfb::CompoundFile::open(fs::File::open(path)?)
            .context("PPT 파일 구조가 손상되었거나 PowerPoint 파일이 아닙니다.")?;
        if file.is_stream("/EncryptedPackage") {
            bail!("암호로 잠긴 PPT입니다. 암호를 해제한 파일을 가져와 주세요.");
        }
        let (Some(user), Some(stream)) = (
            stream(&mut file, "/Current User")?,
            stream(&mut file, "/PowerPoint Document")?,
        ) else {
            bail!(UNSUPPORTED);
        };
        let pictures = self::stream(&mut file, "/Pictures")?.unwrap_or_default();
        if u32_at(&user, 12) == Some(ENCRYPTED_TOKEN) {
            bail!("암호로 잠긴 PPT입니다. 암호를 해제한 파일을 가져와 주세요.");
        }
        let damaged = || anyhow!("PPT 저장 정보가 손상되었습니다.");
        let mut at = u32_at(&user, 16).context(UNSUPPORTED)? as usize;
        // PowerPoint 95 uses the same stream names with another layout.
        if record_at(&stream, at).is_none_or(|r| r.kind != USER_EDIT) {
            bail!(UNSUPPORTED);
        }
        let mut offsets = HashMap::new();
        let mut document_id = None;
        // Each save may append an edit that points back to the previous one.
        loop {
            let edit = record_at(&stream, at)
                .filter(|r| r.kind == USER_EDIT)
                .ok_or_else(damaged)?;
            if u32_at(edit.body, 28).is_some_and(|id| id != 0) {
                bail!("암호로 잠긴 PPT입니다. 암호를 해제한 파일을 가져와 주세요.");
            }
            let previous = u32_at(edit.body, 8).ok_or_else(damaged)? as usize;
            let directory = u32_at(edit.body, 12).ok_or_else(damaged)? as usize;
            if document_id.is_none() {
                document_id = u32_at(edit.body, 16);
            }
            let directory = record_at(&stream, directory)
                .filter(|r| r.kind == PERSIST_DIRECTORY)
                .ok_or_else(damaged)?;
            let mut words = directory
                .body
                .chunks_exact(4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            while let Some(head) = words.next() {
                for i in 0..head >> 20 {
                    let offset = words.next().ok_or_else(damaged)?;
                    offsets.entry((head & 0xF_FFFF) + i).or_insert(offset as usize);
                }
            }
            if previous == 0 {
                break;
            }
            // Offsets only go back; anything else would be a cycle.
            if previous >= at {
                return Err(damaged());
            }
            at = previous;
        }
        Ok(Deck { document_id: document_id.ok_or_else(damaged)?, stream, pictures, offsets })
    }
    fn object(&self, id: u32, kind: u16) -> Option<&[u8]> {
        record_at(&self.stream, *self.offsets.get(&id)?)
            .filter(|r| r.kind == kind)
            .map(|r| r.body)
    }
    fn document(&self) -> Result<&[u8]> {
        self.object(self.document_id, DOCUMENT)
            .context("PPT 문서 정보가 손상되었습니다.")
    }
}
fn stream(file: &mut cfb::CompoundFile<fs::File>, name: &str) -> Result<Option<Vec<u8>>> {
    if !file.is_stream(name) {
        return Ok(None);
    }
    let mut input = file.open_stream(name)?;
    if input.seek(SeekFrom::End(0))? > MAX_STREAM {
        bail!("PPT 내부 자료가 크기 제한을 초과했습니다.");
    }
    input.seek(SeekFrom::Start(0))?;
    let mut out = Vec::new();
    input
        .take(MAX_STREAM)
        .read_to_end(&mut out)
        .context("PPT 내부 자료가 손상되었습니다.")?;
    Ok(Some(out))
}

#[derive(Clone, Copy)]
struct Record<'a> {
    container: bool,
    instance: u16,
    kind: u16,
    body: &'a [u8],
}
fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn record_at(b: &[u8], at: usize) -> Option<Record<'_>> {
    let head = u16_at(b, at)?;
    let kind = u16_at(b, at.checked_add(2)?)?;
    let len = u32_at(b, at.checked_add(4)?)? as usize;
    let start = at.checked_add(8)?;
    Some(Record {
        container: head & 0xF == 0xF,
        instance: head >> 4,
        kind,
        body: b.get(start..start.checked_add(len)?)?,
    })
}
/// Child records; iteration ends at the first one that does not fit.
fn children(body: &[u8]) -> impl Iterator<Item = Record<'_>> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let r = record_at(body, at)?;
        at += 8 + r.body.len();
        Some(r)
    })
}

struct Entry {
    persist: u32,
    id: u32,
    texts: Vec<String>,
}
/// Slides (`instance` 0) or notes pages (2) in order, with their outline text.
fn entries(document: &[u8], instance: u16) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for list in children(document).filter(|r| r.kind == SLIDE_LIST && r.instance == instance) {
        for r in children(list.body) {
            if r.kind == SLIDE_PERSIST {
                if let (Some(persist), Some(id)) = (u32_at(r.body, 0), u32_at(r.body, 12)) {
                    out.push(Entry { persist, id, texts: Vec::new() });
                }
            } else if let Some(entry) = out.last_mut() {
                if r.kind == TEXT_HEADER {
                    // One header per placeholder, even an empty one, so that
                    // outline references keep their index.
                    entry.texts.push(String::new());
                } else if let (Some(text), Some(last)) = (text_of(r), entry.texts.last_mut()) {
                    last.push_str(&text);
                }
            }
        }
    }
    out
}
fn text_of(r: Record) -> Option<String> {
    let raw = match r.kind {
        TEXT_CHARS => String::from_utf16_lossy(
            &r.body
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        ),
        // The low bytes of UTF-16 code units, not a legacy code page.
        TEXT_BYTES => r.body.iter().map(|b| *b as char).collect(),
        _ => return None,
    };
    Some(
        raw.chars()
            .map(|c| if matches!(c, '\r' | '\u{b}') { '\n' } else { c })
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect(),
    )
}
fn joined(texts: &[String]) -> String {
    texts
        .iter()
        .map(|t| t.trim())
        // A lone asterisk stands for a slide number, date or footer field.
        .filter(|t| !t.is_empty() && *t != "*")
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Default)]
struct Content {
    texts: Vec<String>,
    outline: HashSet<usize>,
    pictures: Vec<u32>,
}
/// Text and picture references of a drawing, in shape order (tables are groups
/// of shapes, so their cells are covered too).
fn collect(r: Record, outline: &[String], found: &mut Content, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    if r.kind == CLIENT_TEXTBOX {
        for child in children(r.body) {
            if child.kind == OUTLINE_TEXT_REF {
                let index = u32_at(child.body, 0).map(|i| i as usize);
                if let Some((i, text)) = index.and_then(|i| Some((i, outline.get(i)?))) {
                    if found.outline.insert(i) {
                        found.texts.push(text.clone());
                    }
                }
            } else if let Some(text) = text_of(child) {
                found.texts.push(text);
            }
        }
    } else if r.kind == SHAPE_OPTIONS {
        for property in r.body.chunks_exact(6).take(r.instance as usize) {
            if u16_at(property, 0).is_some_and(|id| id & 0x3FFF == PICTURE_PROPERTY) {
                found.pictures.extend(u32_at(property, 2).filter(|i| *i > 0));
            }
        }
    } else if r.container {
        for child in children(r.body) {
            collect(child, outline, found, depth + 1);
        }
    }
}
/// Bodies of the picture store entries; shapes refer to them by 1-based index.
fn blip_store(document: &[u8]) -> Vec<&[u8]> {
    children(document)
        .filter(|r| r.kind == DRAWING_GROUP)
        .flat_map(|r| children(r.body))
        .flat_map(|r| children(r.body))
        .filter(|r| r.kind == BLIP_STORE)
        .flat_map(|r| children(r.body))
        .filter(|r| r.kind == BLIP_ENTRY)
        .map(|r| r.body)
        .collect()
}
fn picture(entry: &[u8], pictures: &[u8]) -> Option<(&'static str, &'static str, Vec<u8>)> {
    let blip = record_at(pictures, u32_at(entry, 28)? as usize)?;
    // One or two 16-byte checksums and a tag byte precede the file itself.
    [17, 33].into_iter().find_map(|skip| {
        let data = blip.body.get(skip..)?;
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(("png", "image/png", data.to_vec()))
        } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(("jpg", "image/jpeg", data.to_vec()))
        } else {
            None
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    fn rec(head: u16, kind: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(head.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }
    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    fn chars(text: &str) -> Vec<u8> {
        rec(0, TEXT_CHARS, &text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>())
    }
    fn shape(content: &[u8]) -> Vec<u8> {
        rec(0xF, 0xF004, content)
    }
    fn textbox(content: &[u8]) -> Vec<u8> {
        shape(&rec(0xF, CLIENT_TEXTBOX, content))
    }
    fn page(kind: u16, notes_id: u32, shapes: &[Vec<u8>]) -> Vec<u8> {
        let mut body = rec(2, SLIDE_ATOM, &words(&[0, 0, 0, 0, notes_id, 0]));
        body.extend(rec(0xF, DRAWING, &rec(0xF, 0xF002, &rec(0xF, 0xF003, &shapes.concat()))));
        rec(0xF, kind, &body)
    }
    /// Two slides whose presentation order differs from their stored order, the
    /// second rewritten by a later save.
    pub(crate) fn fixture(path: &Path, token: u32) {
        let header = rec(0, TEXT_HEADER, &words(&[0]));
        let mut list = rec(0, SLIDE_PERSIST, &words(&[3, 0, 0, 257, 0]));
        list.extend([header.clone(), chars("첫 슬라이드 제목\r둘째 줄")].concat());
        list.extend(rec(0, SLIDE_PERSIST, &words(&[2, 0, 0, 256, 0])));
        list.extend([header, rec(0, TEXT_BYTES, b"Last title")].concat());
        let mut entry = vec![0u8; 36];
        entry[28..32].copy_from_slice(&0u32.to_le_bytes());
        let store = rec(0xF, BLIP_STORE, &rec(2, BLIP_ENTRY, &entry));
        let document = rec(0xF, DOCUMENT, &[
            rec(0xF, DRAWING_GROUP, &rec(0xF, 0xF000, &store)),
            rec(0xF, SLIDE_LIST, &list),
            rec(0x2F, SLIDE_LIST, &rec(0, SLIDE_PERSIST, &words(&[4, 0, 0, 900, 0]))),
        ].concat());
        let picture = [PICTURE_PROPERTY.to_le_bytes().to_vec(), words(&[1])].concat();
        let objects = [
            document,
            page(SLIDE, 0, &[textbox(&chars("예전 내용"))]),
            page(SLIDE, 900, &[
                textbox(&rec(0, OUTLINE_TEXT_REF, &words(&[0]))),
                rec(0xF, 0xF003, &textbox(&chars("표 셀"))),
                shape(&rec(0x13, SHAPE_OPTIONS, &picture)),
                textbox(&chars("*")),
            ]),
            page(NOTES, 0, &[textbox(&chars("발표자 설명"))]),
        ];
        let mut stream = Vec::new();
        let mut directory = vec![(4 << 20) | 1];
        for object in objects {
            directory.push(stream.len() as u32);
            stream.extend(object);
        }
        let mut save = |stream: &mut Vec<u8>, directory: &[u32], previous: u32| {
            let at = stream.len() as u32;
            stream.extend(rec(0, PERSIST_DIRECTORY, &words(directory)));
            let edit = stream.len() as u32;
            stream.extend(rec(0, USER_EDIT, &words(&[0, 0, previous, at, 1, 5, 0])));
            edit
        };
        let first = save(&mut stream, &directory, 0);
        let rewritten = stream.len() as u32;
        stream.extend(page(SLIDE, 0, &[textbox(&chars("새 내용"))]));
        let last = save(&mut stream, &[(1 << 20) | 2, rewritten], first);
        let mut file = cfb::create(path).unwrap();
        let user = rec(0, 0x0FF6, &words(&[20, token, last]));
        file.create_stream("/Current User").unwrap().write_all(&user).unwrap();
        file.create_stream("/PowerPoint Document").unwrap().write_all(&stream).unwrap();
        let blip = rec(0x6E00, 0xF01E, &[&[0u8; 17][..], b"\x89PNG\r\n\x1a\nimage"].concat());
        file.create_stream("/Pictures").unwrap().write_all(&blip).unwrap();
        file.flush().unwrap();
    }

    #[test]
    fn reads_order_outline_tables_notes_images_and_latest_save() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("deck.ppt");
        fixture(&path, 0xE391_C05F);
        assert!(is_binary(&path).unwrap());
        assert_eq!(slide_count(&path).unwrap(), 2);
        let slides = read(&path, 100).unwrap();
        assert_eq!(slides[0].text, "첫 슬라이드 제목\n둘째 줄\n표 셀\n발표자 노트:\n발표자 설명");
        assert_eq!(slides[1].text, "새 내용\nLast title");
        let (ext, mime, data) = slides[0].images[0].data.as_ref().unwrap();
        assert_eq!((*ext, *mime, data.ends_with(b"image")), ("png", "image/png", true));
        assert!(slides[1].images.is_empty());
        assert!(read(&path, 1).is_err());
    }
    #[test]
    fn rejects_encrypted_and_damaged_files_without_panicking() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("deck.ppt");
        fixture(&path, ENCRYPTED_TOKEN);
        assert!(read(&path, 100).err().unwrap().to_string().contains("암호"));
        fixture(&path, 0xE391_C05F);
        let good = fs::read(&path).unwrap();
        for at in (0..good.len()).step_by(3) {
            let mut bad = good.clone();
            bad[at] ^= 0xFF;
            fs::write(&path, &bad).unwrap();
            let _ = read(&path, 100);
        }
        for len in (0..good.len()).step_by(97) {
            fs::write(&path, &good[..len]).unwrap();
            let _ = read(&path, 100);
        }
    }
}
