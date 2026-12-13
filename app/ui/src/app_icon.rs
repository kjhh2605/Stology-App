//! Apply the running icon and persist it as a Finder custom icon on the installed app.
//! Keep the signed .icns intact. FinderInfo makes codesign --strict reject a customized
//! copy until reset, so never customize a build, staging or QA bundle.

use crate::theme::ThemeId;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSBitmapImageRep, NSCalibratedRGBColorSpace, NSCompositingOperation,
    NSGraphicsContext, NSImage, NSImageInterpolation, NSWorkspace, NSWorkspaceIconCreationOptions,
};
use objc2_foundation::NSUserDefaults;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSZeroRect};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::path::Path;

const ICON_PX: usize = 512;
const TILE_INSET: usize = 50; // 100 / 1024 standard macOS icon grid padding
const TILE_PX: usize = ICON_PX - TILE_INSET * 2; // 412 / 512 = 824 / 1024
const SOURCE_HUE_DEG: f64 = 245.5;

#[derive(Clone, Copy, Debug)]
struct IconTone {
    /// Target hue in degrees `[0, 360)`.
    hue: f64,
    /// Multiplier applied to the source ribbon's HSL saturation.
    sat_scale: f64,
    /// Power curve on HSL lightness (`L^light_power`), keeping white (1.0) pinned at 1.0.
    light_power: f64,
    /// Fraction of the source ribbon's subtle fold hue drift preserved around `hue`.
    hue_spread: f64,
}

fn tone_for(id: ThemeId) -> Option<IconTone> {
    match id {
        ThemeId::Lavender => None,
        ThemeId::Gray => Some(IconTone {
            hue: 222.0,
            sat_scale: 0.14,
            light_power: 1.52,
            hue_spread: 0.15,
        }),
        ThemeId::Green => Some(IconTone {
            hue: 156.0,
            sat_scale: 0.74,
            light_power: 1.48,
            hue_spread: 0.75,
        }),
        ThemeId::Blue => Some(IconTone {
            hue: 217.0,
            sat_scale: 0.92,
            light_power: 1.24,
            hue_spread: 0.85,
        }),
        ThemeId::Rose => Some(IconTone {
            hue: 341.0,
            sat_scale: 0.78,
            light_power: 1.24,
            hue_spread: 0.80,
        }),
        ThemeId::Amber => Some(IconTone {
            hue: 30.0,
            sat_scale: 0.88,
            light_power: 1.38,
            hue_spread: 0.75,
        }),
    }
}

struct IconCache {
    /// Canonical 512×512 premultiplied RGBA base icon (Lavender S ribbon + squircle framing).
    base_rgba: Vec<u8>,
    /// Cached `NSImage` per `ThemeId::ALL` index.
    images: [Option<Retained<NSImage>>; 6],
}

thread_local! {
    static CACHE: RefCell<Option<IconCache>> = const { RefCell::new(None) };
}

fn theme_index(id: ThemeId) -> usize {
    match id {
        ThemeId::Lavender => 0,
        ThemeId::Gray => 1,
        ThemeId::Green => 2,
        ThemeId::Blue => 3,
        ThemeId::Rose => 4,
        ThemeId::Amber => 5,
    }
}

/// Apply the app icon matching `id` to the running `NSApplication`.
pub unsafe fn apply(id: ThemeId) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    CACHE.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.is_none() {
            *guard = init_cache();
        }
        let Some(cache) = guard.as_mut() else {
            return;
        };
        let idx = theme_index(id);
        if cache.images[idx].is_none() {
            let mut pixels = cache.base_rgba.clone();
            if let Some(tone) = tone_for(id) {
                recolor_premultiplied_rgba(&mut pixels, tone);
            }
            cache.images[idx] = image_from_premultiplied_rgba(&pixels, ICON_PX, ICON_PX);
        }
        if let Some(image) = cache.images[idx].as_deref() {
            app.setApplicationIconImage(Some(image));
            persist_installed_icon(id, image);
            app.dockTile().display();
        }
    });
}

const INSTALLED_APP: &str = "/Applications/Stology.app";

unsafe fn persist_installed_icon(id: ThemeId, image: &NSImage) {
    let bundle = Path::new(INSTALLED_APP);
    let executable = bundle.join("Contents/MacOS/stology-local");
    if std::env::current_exe().ok().as_ref() != Some(&executable) || bundle.is_symlink() {
        return;
    }
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str("StologyManagedIcon");
    let previous = defaults.stringForKey(&key).map(|s| s.to_string());
    match sync_icon(bundle, id, image, previous.as_deref()) {
        Ok(IconChange::Reset) => defaults.removeObjectForKey(&key),
        Ok(IconChange::Saved(marker)) => {
            defaults.setObject_forKey(Some(&NSString::from_str(&marker)), &key)
        }
        Ok(IconChange::Unchanged) => {}
        Err(err) => eprintln!("앱 아이콘을 저장하지 못했습니다: {err}"),
    }
}

// Finder stores a directory's custom icon in the resource fork of its hidden Icon file.
// Fingerprint the actual result, since Finder re-encodes the image on write.
fn fingerprint(icon: &Path) -> std::io::Result<String> {
    let mut fork = std::fs::File::open(icon.join("..namedfork/rsrc"))?;
    let mut hash = Sha256::new();
    std::io::copy(&mut fork, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Debug, PartialEq)]
enum IconChange {
    Unchanged,
    Reset,
    Saved(String),
}

fn sync_icon(
    bundle: &Path,
    id: ThemeId,
    image: &NSImage,
    previous: Option<&str>,
) -> std::io::Result<IconChange> {
    let icon = bundle.join("Icon\r");
    let reset = id == ThemeId::Lavender;
    match icon.symlink_metadata() {
        Ok(meta) => {
            if !meta.is_file() {
                return Ok(IconChange::Unchanged);
            }
            let Some((theme, digest)) = previous.and_then(|s| s.split_once(':')) else {
                return Ok(IconChange::Unchanged);
            };
            if theme == id.key() || digest != fingerprint(&icon)? {
                return Ok(IconChange::Unchanged);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if reset {
                return Ok(IconChange::Unchanged);
            }
        }
        Err(e) => return Err(e),
    }
    let path = NSString::from_str(bundle.to_str().ok_or(std::io::ErrorKind::InvalidInput)?);
    if !NSWorkspace::sharedWorkspace().setIcon_forFile_options(
        (!reset).then_some(image),
        &path,
        NSWorkspaceIconCreationOptions::empty(),
    ) {
        return Err(std::io::Error::other("Finder 아이콘 변경 실패"));
    }
    if reset {
        return Ok(IconChange::Reset);
    }
    Ok(IconChange::Saved(format!(
        "{}:{}",
        id.key(),
        fingerprint(&icon)?
    )))
}

unsafe fn init_cache() -> Option<IconCache> {
    // The startup NSApplication image can already contain yesterday's tint.
    // Always start with the untouched bundle resource, including when resetting.
    let source = load_source_icon()?;
    let tile = rasterize_image(&source, TILE_PX, TILE_PX)?;
    let framed = frame_in_squircle(&tile, TILE_PX, ICON_PX, TILE_INSET);
    Some(IconCache {
        base_rgba: framed,
        images: [None, None, None, None, None, None],
    })
}

unsafe fn load_source_icon() -> Option<Retained<NSImage>> {
    let bundle: Retained<AnyObject> = msg_send![class!(NSBundle), mainBundle];
    let name = NSString::from_str("StologyLocal");
    let bundled: Option<Retained<NSImage>> = msg_send![&bundle, imageForResource: &*name];
    if bundled.is_some() {
        return bundled;
    }
    for rel in [
        concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/StologyLocal.icns"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/StologyLocal.png"),
    ] {
        let path = NSString::from_str(rel);
        if let Some(img) = NSImage::initWithContentsOfFile(NSImage::alloc(), &path) {
            return Some(img);
        }
    }
    None
}

unsafe fn rasterize_image(image: &NSImage, width: usize, height: usize) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
        NSBitmapImageRep::alloc(),
        std::ptr::null_mut(),
        width as isize,
        height as isize,
        8,
        4,
        true,
        false,
        NSCalibratedRGBColorSpace,
        (width * 4) as isize,
        32,
    )?;
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    ctx.setImageInterpolation(NSImageInterpolation::High);
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(
            NSPoint::new(0., 0.),
            NSSize::new(width as f64, height as f64),
        ),
        NSZeroRect,
        NSCompositingOperation::Copy,
        1.0,
    );
    NSGraphicsContext::restoreGraphicsState_class();
    let ptr = rep.bitmapData();
    if ptr.is_null() {
        return None;
    }
    let slice = std::slice::from_raw_parts(ptr, width * height * 4);
    Some(slice.to_vec())
}

unsafe fn image_from_premultiplied_rgba(
    rgba: &[u8],
    width: usize,
    height: usize,
) -> Option<Retained<NSImage>> {
    if rgba.len() != width * height * 4 {
        return None;
    }
    let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
        NSBitmapImageRep::alloc(),
        std::ptr::null_mut(),
        width as isize,
        height as isize,
        8,
        4,
        true,
        false,
        NSCalibratedRGBColorSpace,
        (width * 4) as isize,
        32,
    )?;
    let ptr = rep.bitmapData();
    if ptr.is_null() {
        return None;
    }
    std::ptr::copy_nonoverlapping(rgba.as_ptr(), ptr, rgba.len());
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(width as f64, height as f64));
    image.addRepresentation(&rep);
    Some(image)
}

#[cfg(test)]
fn has_transparent_corners(rgba: &[u8], width: usize, height: usize) -> bool {
    if rgba.len() < width * height * 4 || width < 2 || height < 2 {
        return false;
    }
    let corners = [
        0,
        width - 1,
        (height - 1) * width,
        (height - 1) * width + (width - 1),
    ];
    corners.iter().all(|&idx| rgba[idx * 4 + 3] < 16)
}

#[cfg(test)]
fn looks_like_stology_ribbon(rgba: &[u8]) -> bool {
    let mut indigo_pixels = 0usize;
    let total = rgba.len() / 4;
    // Sample every 4th pixel for speed; the ribbon covers ~30% of the icon (~15-20% of canvas).
    for i in (0..total).step_by(4) {
        let base = i * 4;
        let a = rgba[base + 3];
        if a < 128 {
            continue;
        }
        let alpha = a as f64 / 255.0;
        let r = (rgba[base] as f64 / 255.0 / alpha).clamp(0.0, 1.0);
        let g = (rgba[base + 1] as f64 / 255.0 / alpha).clamp(0.0, 1.0);
        let b = (rgba[base + 2] as f64 / 255.0 / alpha).clamp(0.0, 1.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let chroma = max - min;
        if chroma < 0.15 {
            continue;
        }
        let hue = rgb_hue_deg(r, g, b, max, chroma);
        if wrap_angle_deg(hue - SOURCE_HUE_DEG).abs() < 35.0 {
            indigo_pixels += 1;
        }
    }
    indigo_pixels > (total / 4) / 25
}

/// Superellipse (`n = 5`) distance from the macOS continuous squircle boundary.
/// Values `< 1.0` are inside, `1.0` is the boundary, `> 1.0` is outside.
fn squircle_metric(x: f64, y: f64, origin: f64, side: f64) -> f64 {
    let nx = ((x + 0.5 - origin) / side * 2.0 - 1.0).abs();
    let ny = ((y + 0.5 - origin) / side * 2.0 - 1.0).abs();
    (nx.powf(5.0) + ny.powf(5.0)).powf(0.2)
}

/// Place a full-bleed square tile into a transparent canvas with macOS continuous
/// squircle masking, subtle outer hairline, and soft bottom drop shadow.
fn frame_in_squircle(tile: &[u8], tile_px: usize, canvas_px: usize, inset: usize) -> Vec<u8> {
    let mut out = vec![0u8; canvas_px * canvas_px * 4];
    let side = tile_px as f64;
    let origin = inset as f64;
    // Pixel width in normalized squircle metric for smooth ~1.5px anti-aliasing.
    let aa = 2.4 / side;
    let shadow_dy = side * (6.0 / 412.0);
    let shadow_blur = side * (22.0 / 412.0);

    for y in 0..canvas_px {
        for x in 0..canvas_px {
            let m = squircle_metric(x as f64, y as f64, origin, side);
            let tile_alpha = if m <= 1.0 - aa {
                1.0
            } else if m >= 1.0 + aa {
                0.0
            } else {
                (1.0 + aa - m) / (2.0 * aa)
            };

            // Soft downward drop shadow behind the squircle (matches macOS icon elevation).
            let shadow_m = squircle_metric(x as f64, y as f64 - shadow_dy, origin, side);
            let shadow_alpha = if shadow_m <= 1.0 {
                0.20
            } else {
                let dist_px = (shadow_m - 1.0) * (side * 0.5);
                if dist_px < shadow_blur {
                    let t = dist_px / shadow_blur;
                    0.20 * (-3.2 * t * t).exp()
                } else {
                    0.0
                }
            };

            let (mut tr, mut tg, mut tb) = (0.0, 0.0, 0.0);
            if tile_alpha > 0.0 {
                let tx = (x as isize - inset as isize).clamp(0, tile_px as isize - 1) as usize;
                let ty = (y as isize - inset as isize).clamp(0, tile_px as isize - 1) as usize;
                let sidx = (ty * tile_px + tx) * 4;
                let sa = tile[sidx + 3] as f64 / 255.0;
                if sa > 0.0 {
                    tr = (tile[sidx] as f64 / 255.0 / sa).clamp(0.0, 1.0);
                    tg = (tile[sidx + 1] as f64 / 255.0 / sa).clamp(0.0, 1.0);
                    tb = (tile[sidx + 2] as f64 / 255.0 / sa).clamp(0.0, 1.0);
                }
                // Subtle 1px dark hairline along the outer edge so white tiles stay defined on light Docks.
                let edge_band = ((m - (1.0 - 4.5 / side)) / (3.0 / side)).clamp(0.0, 1.0);
                if edge_band > 0.0 {
                    let darken = 1.0 - 0.07 * edge_band;
                    tr *= darken;
                    tg *= darken;
                    tb *= darken;
                }
            }

            // Porter-Duff source-over: tile over pure black drop shadow.
            let out_a = tile_alpha + shadow_alpha * (1.0 - tile_alpha);
            if out_a <= 0.0 {
                continue;
            }
            let out_r_pre = tr * tile_alpha;
            let out_g_pre = tg * tile_alpha;
            let out_b_pre = tb * tile_alpha;

            let didx = (y * canvas_px + x) * 4;
            out[didx] = (out_r_pre * 255.0).round().clamp(0.0, 255.0) as u8;
            out[didx + 1] = (out_g_pre * 255.0).round().clamp(0.0, 255.0) as u8;
            out[didx + 2] = (out_b_pre * 255.0).round().clamp(0.0, 255.0) as u8;
            out[didx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn recolor_premultiplied_rgba(rgba: &mut [u8], tone: IconTone) {
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let alpha = a as f64 / 255.0;
        let r = (px[0] as f64 / 255.0 / alpha).clamp(0.0, 1.0);
        let g = (px[1] as f64 / 255.0 / alpha).clamp(0.0, 1.0);
        let b = (px[2] as f64 / 255.0 / alpha).clamp(0.0, 1.0);
        let (nr, ng, nb) = recolor_rgb(r, g, b, tone);
        px[0] = (nr * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        px[1] = (ng * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        px[2] = (nb * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

fn recolor_rgb(r: f64, g: f64, b: f64, tone: IconTone) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let chroma = max - min;
    if chroma < 0.004 {
        return (r, g, b);
    }

    let hue = rgb_hue_deg(r, g, b, max, chroma);
    let dh = wrap_angle_deg(hue - SOURCE_HUE_DEG);
    if dh.abs() >= 60.0 {
        return (r, g, b);
    }

    let l = 0.5 * (max + min);
    let denom = (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let s = (chroma / denom).clamp(0.0, 1.0);

    let new_h = (tone.hue + dh * tone.hue_spread).rem_euclid(360.0);
    let new_s = (s * tone.sat_scale).clamp(0.0, 1.0);
    let new_l = l.clamp(0.0, 1.0).powf(tone.light_power);
    let (tr, tg, tb) = hsl_to_rgb(new_h, new_s, new_l);

    // Smooth chroma ramp avoids touching near-white background noise while keeping
    // anti-aliased ribbon edges completely free of indigo fringe.
    let w_chroma = smoothstep(0.004, 0.020, chroma);
    let w_hue = 1.0 - smoothstep(42.0, 60.0, dh.abs());
    let w = w_chroma * w_hue;
    (r + (tr - r) * w, g + (tg - g) * w, b + (tb - b) * w)
}

fn rgb_hue_deg(r: f64, g: f64, b: f64, max: f64, chroma: f64) -> f64 {
    let h = if (max - r).abs() < 1e-12 {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if (max - g).abs() < 1e-12 {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    (h * 60.0).rem_euclid(360.0)
}

fn hsl_to_rgb(h_deg: f64, s: f64, l: f64) -> (f64, f64, f64) {
    if s <= 1e-6 {
        return (l, l, l);
    }
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h_deg / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = match h_deg {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    )
}

fn wrap_angle_deg(deg: f64) -> f64 {
    ((deg + 180.0).rem_euclid(360.0)) - 180.0
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_and_neutral_shadow_pixels_stay_unchanged_for_every_theme() {
        for id in ThemeId::ALL {
            let Some(tone) = tone_for(id) else {
                continue;
            };
            // Pure white and slight white compression noise
            for (r, g, b) in [
                (1.0, 1.0, 1.0),
                (254.0 / 255.0, 253.0 / 255.0, 254.0 / 255.0),
                (0.25, 0.25, 0.25),
                (0.0, 0.0, 0.0),
            ] {
                let (nr, ng, nb) = recolor_rgb(r, g, b, tone);
                assert!((nr - r).abs() < 1e-6 && (ng - g).abs() < 1e-6 && (nb - b).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn indigo_ribbon_recolors_to_each_theme_family() {
        // Canonical Stology indigo (#4F46E5)
        let (r, g, b) = (79.0 / 255.0, 70.0 / 255.0, 229.0 / 255.0);
        assert!(tone_for(ThemeId::Lavender).is_none());

        let (gr, gg, gb) = recolor_rgb(r, g, b, tone_for(ThemeId::Gray).unwrap());
        assert!(
            (gr.max(gg).max(gb) - gr.min(gg).min(gb)) < 0.12,
            "gray icon should stay low-chroma slate: ({gr}, {gg}, {gb})"
        );

        let (er, eg, eb) = recolor_rgb(r, g, b, tone_for(ThemeId::Green).unwrap());
        assert!(
            eg > er && eg > eb,
            "green icon should be green-dominant: ({er}, {eg}, {eb})"
        );

        let (br, bg, bb) = recolor_rgb(r, g, b, tone_for(ThemeId::Blue).unwrap());
        assert!(
            bb > bg && bg > br,
            "blue icon should be cobalt blue: ({br}, {bg}, {bb})"
        );

        let (rr, rg, rb) = recolor_rgb(r, g, b, tone_for(ThemeId::Rose).unwrap());
        assert!(
            rr > rb && rb > rg,
            "rose icon should be rose-burgundy: ({rr}, {rg}, {rb})"
        );

        let (ar, ag, ab) = recolor_rgb(r, g, b, tone_for(ThemeId::Amber).unwrap());
        assert!(
            ar > ag && ag > ab,
            "amber icon should be warm amber: ({ar}, {ag}, {ab})"
        );
    }

    #[test]
    fn premultiplied_recolor_preserves_alpha_and_transparent_pixels() {
        let mut buf = vec![
            0, 0, 0, 0, // transparent
            40, 35, 115, 128, // 50% alpha premultiplied indigo
            255, 255, 255, 255, // opaque white
        ];
        recolor_premultiplied_rgba(&mut buf, tone_for(ThemeId::Green).unwrap());
        assert_eq!(&buf[0..4], &[0, 0, 0, 0]);
        assert_eq!(buf[7], 128);
        assert!(
            buf[5] > buf[4] && buf[5] > buf[6],
            "semi-transparent indigo should turn green"
        );
        assert!(buf[4] <= buf[7] && buf[5] <= buf[7] && buf[6] <= buf[7]);
        assert_eq!(&buf[8..12], &[255, 255, 255, 255]);
    }

    #[test]
    fn squircle_frame_masks_corners_and_preserves_center() {
        let tile = vec![255u8; 64 * 64 * 4];
        let framed = frame_in_squircle(&tile, 64, 80, 8);
        assert_eq!(framed[3], 0, "top-left corner should be transparent");
        let center = (40 * 80 + 40) * 4;
        assert_eq!(&framed[center..center + 4], &[255, 255, 255, 255]);
        assert!(has_transparent_corners(&framed, 80, 80));
    }

    #[test]
    fn ribbon_detector_distinguishes_indigo_icon_from_neutral() {
        let mut indigo = vec![255u8; 32 * 32 * 4];
        for px in indigo.chunks_exact_mut(4).take(400) {
            px[0] = 79;
            px[1] = 70;
            px[2] = 229;
            px[3] = 255;
        }
        assert!(looks_like_stology_ribbon(&indigo));

        let neutral = vec![180u8; 32 * 32 * 4];
        assert!(!looks_like_stology_ribbon(&neutral));
    }

    #[test]
    fn finder_icon_round_trip_preserves_external_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("Fixture.app");
        std::fs::create_dir(&bundle).unwrap();
        let icon = bundle.join("Icon\r");
        let cache = unsafe { init_cache().unwrap() };
        let image = |id| unsafe {
            let mut pixels = cache.base_rgba.clone();
            recolor_premultiplied_rgba(&mut pixels, tone_for(id).unwrap());
            image_from_premultiplied_rgba(&pixels, ICON_PX, ICON_PX).unwrap()
        };
        let green = image(ThemeId::Green);
        let rose = image(ThemeId::Rose);
        let sync =
            |id, img: &NSImage, marker: Option<&str>| sync_icon(&bundle, id, img, marker).unwrap();
        assert_eq!(sync(ThemeId::Lavender, &green, None), IconChange::Unchanged);
        let IconChange::Saved(first) = sync(ThemeId::Green, &green, None) else {
            panic!()
        };
        assert!(icon.exists());
        assert_eq!(
            sync(ThemeId::Green, &green, Some(&first)),
            IconChange::Unchanged
        );
        assert_eq!(sync(ThemeId::Lavender, &green, None), IconChange::Unchanged);
        let IconChange::Saved(second) = sync(ThemeId::Rose, &rose, Some(&first)) else {
            panic!()
        };
        assert_eq!(
            sync(ThemeId::Lavender, &green, Some(&first)),
            IconChange::Unchanged
        );
        assert_eq!(
            sync(ThemeId::Lavender, &green, Some(&second)),
            IconChange::Reset
        );
        assert!(!icon.exists());
        // A replacement bundle after an update has no Icon file.
        assert!(matches!(
            sync(ThemeId::Rose, &rose, Some(&second)),
            IconChange::Saved(_)
        ));
    }

    #[test]
    fn real_bundled_icon_rasterizes_and_recolors_for_all_themes() {
        unsafe {
            let source = load_source_icon().expect("StologyLocal icon asset should load");
            let tile = rasterize_image(&source, TILE_PX, TILE_PX)
                .expect("source icon should rasterize into RGBA bitmap");
            assert!(looks_like_stology_ribbon(&tile));
            let base = frame_in_squircle(&tile, TILE_PX, ICON_PX, TILE_INSET);
            assert!(has_transparent_corners(&base, ICON_PX, ICON_PX));

            let mut signatures = Vec::new();
            for id in ThemeId::ALL {
                let mut pixels = base.clone();
                if let Some(tone) = tone_for(id) {
                    recolor_premultiplied_rgba(&mut pixels, tone);
                }
                let image = image_from_premultiplied_rgba(&pixels, ICON_PX, ICON_PX)
                    .expect("recolored bitmap should produce an NSImage");
                assert_eq!(image.size(), NSSize::new(ICON_PX as f64, ICON_PX as f64));
                // Sum RGB channels across the ribbon to verify every theme produces a distinct icon.
                let sum: [u64; 3] = pixels.chunks_exact(4).fold([0, 0, 0], |mut acc, p| {
                    acc[0] += p[0] as u64;
                    acc[1] += p[1] as u64;
                    acc[2] += p[2] as u64;
                    acc
                });
                assert!(
                    !signatures.contains(&sum),
                    "duplicate icon coloration for {id:?}"
                );
                signatures.push(sum);
            }
        }
    }
}
