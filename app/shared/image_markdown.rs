//! Standard Markdown image links with optional Stology layout in the title.
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::ops::Range;

#[derive(Clone, Debug)]
pub struct ImageLink {
    pub bytes: Range<usize>,
    pub destination: String,
    pub title: String,
    pub alt: String,
    pub width: Option<f64>,
    pub x: f64,
    pub y: f64,
    pub wrap: bool,
    /// How many of the following blocks sit in the column beside a placed
    /// image. Written only when it is more than the one a placed image always has.
    pub beside: usize,
}
impl ImageLink {
    pub fn markdown(&self, destination: &str, width: f64, x: f64, wrap: bool) -> String {
        self.markdown_at(destination, width, x, wrap, self.y)
    }
    pub fn markdown_at(&self, destination: &str, width: f64, x: f64, wrap: bool, y: f64) -> String {
        let vertical = if y.abs() >= 0.5 { format!(";y={y:.0}") } else { String::new() };
        let beside = if wrap && self.beside > 1 { format!(";beside={}", self.beside) } else { String::new() };
        let title = self.title.split("stology:").next().unwrap_or("").trim();
        let title = if title.is_empty() {
            String::new()
        } else {
            format!("{} ", title.replace('"', "&quot;"))
        };
        format!(
            "![{}](<{}> \"{}stology:width={:.0};x={:.3};wrap={}{beside}{vertical}\")",
            self.alt.replace(']', "\\]"),
            destination,
            title,
            width.clamp(32.0, 4096.0),
            x.clamp(0.0, 1.0),
            if wrap { 1 } else { 0 }
        )
    }
}
/// The Markdown dialect of a note. The editor and the core read note text
/// with these options only, so they agree on blocks, links and images.
pub const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_STRIKETHROUGH);
pub fn parser(source: &str) -> Parser<'_> {
    Parser::new_ext(source, OPTIONS)
}
pub fn images(source: &str) -> Vec<ImageLink> {
    parser(source)
        .into_offset_iter()
        .filter_map(|(event, bytes)| {
            let Event::Start(Tag::Image {
                dest_url, title, ..
            }) = event
            else {
                return None;
            };
            let mut image = ImageLink {
                alt: source[bytes.clone()]
                    .strip_prefix("![")
                    .and_then(|s| s.split_once(']'))
                    .map(|(s, _)| s.to_owned())
                    .unwrap_or_default(),
                bytes,
                destination: dest_url.into_string(),
                title: title.into_string(),
                width: None,
                x: 0.0,
                y: 0.0,
                wrap: false,
                beside: 1,
            };
            if let Some((_, metadata)) = image.title.split_once("stology:") {
                for field in metadata.split(';') {
                    if let Some((key, value)) = field.split_once('=') {
                        match key {
                            "width" => {
                                image.width = value
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|v| v.is_finite())
                                    .map(|v| v.clamp(32.0, 4096.0))
                            }
                            "x" => {
                                image.x = value
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|v| v.is_finite())
                                    .unwrap_or(0.0)
                                    .clamp(0.0, 1.0)
                            }
                            "y" => image.y = value.parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(0.).clamp(-1_000_000., 1_000_000.),
                            "wrap" => image.wrap = value == "1",
                            "beside" => image.beside = value.parse::<usize>().map_or(1, |n| n.clamp(1, 9999)),
                            _ => (),
                        }
                    }
                }
            }
            Some(image)
        })
        .collect()
}
pub fn diagram_filename(file: &str) -> bool {
    let Some(id) = file.strip_suffix(".svg") else { return false };
    id.len() == 36 && id.bytes().enumerate().all(|(i,b)| {
        if matches!(i,8|13|18|23) { b == b'-' } else { b.is_ascii_hexdigit() }
    })
}
/// Rebase only app-owned image links. Never touch code, remote links or prose.
pub fn rebase(source: &str, old_folder: &str, new_folder: &str) -> String {
    let old_depth = old_folder.split('/').filter(|s| !s.is_empty()).count();
    let old_parent = "../".repeat(old_depth);
    let new_parent = "../".repeat(new_folder.split('/').filter(|s| !s.is_empty()).count());
    let mut result = source.to_owned();
    for image in images(source).into_iter().rev() {
        // Preserve legacy links while rebasing new hidden attachments too.
        let Some((directory, file)) = [".images", "이미지", ".diagram"].iter().find_map(|directory| {
            image.destination.strip_prefix(&format!("{old_parent}{directory}/"))
                .map(|file| (*directory, file))
        }) else {
            continue;
        };
        let Some((hash, ext)) = file.rsplit_once('.') else {
            continue;
        };
        if directory == ".diagram" {
            if !diagram_filename(file) { continue; }
        } else if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(ext, "png" | "jpg" | "jpeg")
        {
            continue;
        }
        let raw = &source[image.bytes.clone()];
        if let Some(start) = raw.find("](").map(|p| p + 2) {
            let start = start + usize::from(raw[start..].starts_with('<'));
            if raw[start..].starts_with(&image.destination) {
                result.replace_range(
                    image.bytes.start + start..image.bytes.start + start + image.destination.len(),
                    &format!("{new_parent}{directory}/{file}"),
                );
            }
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_image_links_rebase_without_touching_prose_or_code() {
        let link = format!("![image](<.images/{}.png>)", "b".repeat(64));
        let source = format!("{link}\n\n`.images/example.png`\n\n```\n{link}\n```");
        let moved = rebase(&source, "", "unit/notes");
        assert_eq!(moved.matches("../../.images/").count(), 1);
        assert_eq!(rebase(&moved, "unit/notes", ""), source);
    }
    #[test]
    fn layout_roundtrip_and_rebase() {
        let hash = "a".repeat(64);
        let source = format!("앞\n![그림](이미지/{hash}.png)\n뒤");
        let image = images(&source).remove(0);
        let markup = image.markdown(&image.destination, 237.0, 0.7, true);
        let restored = images(&markup).remove(0);
        assert_eq!(restored.width, Some(237.0));
        assert_eq!(restored.x, 0.7);
        assert!(restored.wrap);
        assert_eq!(restored.beside, 1);
        assert!(!markup.contains("beside"), "one side block is what a placed image has without the key");
        let stacked = ImageLink { beside: 3, ..restored.clone() };
        let counted = stacked.markdown(&stacked.destination, 237.0, 0.7, true);
        assert!(counted.ends_with("wrap=1;beside=3\")"), "{counted}");
        assert_eq!(images(&counted).remove(0).beside, 3);
        // A whole-row image has no column to count.
        assert!(!stacked.markdown(&stacked.destination, 237.0, 0.0, false).contains("beside"));
        assert_eq!(images("![a](a.png \"stology:width=90;x=0.000;wrap=1;beside=x\")").remove(0).beside, 1);
        let moved = rebase(&markup, "", "a/b");
        assert!(moved.contains("../../이미지/"));
        assert_eq!(rebase(&moved, "a/b", ""), markup);
        let code = format!("```\n{markup}\n```");
        assert_eq!(rebase(&code, "", "a"), code);
    }
    /// Audit I-2. With every parser option on, the lines from a rule that
    /// follows a blank line to the next rule are a metadata block, and an
    /// image written between them is not found.
    #[test]
    fn an_image_between_two_rules_is_found() {
        let source = "---\n글\n![첫째](a.png)\n---\n\n뒤\n\n---\n글\n\n![둘째](b.png)\n\n---\n";
        let found: Vec<_> = images(source).into_iter().map(|image| image.destination).collect();
        assert_eq!(found, ["a.png", "b.png"]);
    }
}
