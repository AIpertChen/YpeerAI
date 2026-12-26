//! Procedural application icon: deep blue-violet rounded square with a neon
//! cyan -> violet route polyline and nodes (entry x exit route motif).
//!
//! The artwork is generated from code at build/run time — the repository
//! carries no binary icon assets, so it stays fully text and can be synced
//! anywhere. This file is shared verbatim between the application
//! (`mod icon` in main.rs, window/taskbar icon) and `build.rs`
//! (`#[path = "src/icon.rs"]`, ICO embedded into the Windows PE), so the
//! two can never drift apart. Pure `std`, no dependencies.
//!
//! Rendering is analytic: every pixel evaluates signed distances to the
//! rounded-square background, the polyline segments and the node circles,
//! with 4x supersampling for anti-aliasing.

/// Sizes embedded in the ICO, smallest to largest.
pub const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

const SS: u32 = 4; // supersample factor per axis

type Rgb = (f32, f32, f32);

const GRAD_TOP: Rgb = (13.0, 18.0, 58.0); // #0D123A
const GRAD_MID: Rgb = (32.0, 27.0, 92.0); // #201B5C
const GRAD_BOT: Rgb = (74.0, 38.0, 140.0); // #4A268C
const CYAN: Rgb = (56.0, 225.0, 255.0);
const SKY: Rgb = (110.0, 170.0, 255.0);
const VIOLET: Rgb = (157.0, 123.0, 255.0);
const MAGENTA: Rgb = (255.0, 110.0, 199.0);
const BORDER: (Rgb, f32) = ((120.0, 140.0, 255.0), 90.0 / 255.0);

/// Route polyline in normalized icon coordinates: entry (bottom-left)
/// -> hops -> exit (top-right).
const PTS: [(f32, f32); 4] = [(0.24, 0.74), (0.42, 0.52), (0.58, 0.64), (0.76, 0.30)];
const SEG_COLORS: [Rgb; 3] = [CYAN, SKY, VIOLET];
const NODE_COLORS: [Rgb; 4] = [CYAN, VIOLET, VIOLET, MAGENTA];

fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

/// Source-over composite of `src` (rgb, alpha 0..1) onto premultiplied `dst`.
fn over(dst: &mut [f32; 4], src: Rgb, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    dst[0] = src.0 * a + dst[0] * (1.0 - a);
    dst[1] = src.1 * a + dst[1] * (1.0 - a);
    dst[2] = src.2 * a + dst[2] * (1.0 - a);
    dst[3] = a + dst[3] * (1.0 - a);
}

/// Signed distance to a rounded rectangle centered at (0.5, 0.5).
fn rounded_rect_sdf(x: f32, y: f32, half: f32, radius: f32) -> f32 {
    let qx = (x - 0.5).abs() - (half - radius);
    let qy = (y - 0.5).abs() - (half - radius);
    let ax = qx.max(0.0);
    let ay = qy.max(0.0);
    (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - radius
}

/// Distance from point to segment, plus the clamped parameter along it.
fn segment_dist(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (cx, cy) = (a.0 + dx * t, a.1 + dy * t);
    ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt()
}

/// Evaluate the artwork at normalized coordinates; returns premultiplied
/// RGBA with rgb in 0..255 and alpha in 0..1.
fn shade(x: f32, y: f32) -> [f32; 4] {
    let margin = 0.045;
    let half = 0.5 - margin;
    let sdf = rounded_rect_sdf(x, y, half, 0.22);
    if sdf > 0.004 {
        return [0.0; 4];
    }
    // Diagonal gradient background.
    let t = (x + y) * 0.5;
    let bg = if t < 0.5 {
        lerp(GRAD_TOP, GRAD_MID, t * 2.0)
    } else {
        lerp(GRAD_MID, GRAD_BOT, (t - 0.5) * 2.0)
    };
    let mut px = [bg.0, bg.1, bg.2, 1.0];

    // Subtle inner border along the rounded edge.
    let border_w = 0.006;
    if sdf > -border_w {
        over(&mut px, BORDER.0, BORDER.1);
    }

    // Neon glow: soft falloff around the polyline and the nodes,
    // approximating a gaussian blur of a thick stroked copy.
    let mut glow = 0.0f32;
    let mut glow_rgb = (120.0, 160.0, 255.0);
    for i in 0..3 {
        let d = segment_dist(x, y, PTS[i], PTS[i + 1]);
        let g = (-(d / 0.045).powi(2)).exp() * 0.55;
        if g > glow {
            glow = g;
            glow_rgb = SEG_COLORS[i];
        }
    }
    for &(nx, ny) in &PTS {
        let d = ((x - nx) * (x - nx) + (y - ny) * (y - ny)).sqrt();
        let g = (-(d / 0.06).powi(2)).exp() * 0.45;
        if g > glow {
            glow = g;
            glow_rgb = (120.0, 160.0, 255.0);
        }
    }
    if glow > 0.003 {
        over(&mut px, glow_rgb, glow);
    }

    // Main polyline (thick enough to read at 16 px), round caps/joins
    // fall out of the segment distance.
    let line_half = 0.052 * 0.5;
    for i in 0..3 {
        if segment_dist(x, y, PTS[i], PTS[i + 1]) <= line_half {
            over(&mut px, SEG_COLORS[i], 1.0);
        }
    }

    // Nodes: neon ring with a white core; endpoints bigger.
    for (i, &(nx, ny)) in PTS.iter().enumerate() {
        let r = if i == 0 || i == PTS.len() - 1 {
            0.058
        } else {
            0.046
        };
        let d = ((x - nx) * (x - nx) + (y - ny) * (y - ny)).sqrt();
        if d <= r {
            over(&mut px, NODE_COLORS[i], 1.0);
            if d <= r * 0.55 {
                over(&mut px, (255.0, 255.0, 255.0), 1.0);
            }
        }
    }

    // Clip to the rounded square (supersampling softens the edge).
    if sdf > 0.0 {
        px = [0.0; 4];
    }
    px
}

/// Render the icon at `size` x `size` as straight (non-premultiplied)
/// RGBA bytes, row-major, top row first.
pub fn render_rgba(size: u32) -> Vec<u8> {
    assert!(size > 0, "icon size must be positive");
    let hi = size * SS;
    let mut acc = vec![[0.0f32; 4]; (size * size) as usize];
    for hy in 0..hi {
        let y = (hy as f32 + 0.5) / hi as f32;
        for hx in 0..hi {
            let x = (hx as f32 + 0.5) / hi as f32;
            let s = shade(x, y);
            let cell = &mut acc[((hy / SS) * size + hx / SS) as usize];
            for c in 0..4 {
                cell[c] += s[c];
            }
        }
    }
    let n = (SS * SS) as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for cell in acc {
        let a = (cell[3] / n).clamp(0.0, 1.0);
        for &channel in cell.iter().take(3) {
            // Un-premultiply; fully transparent pixels stay black.
            let v = if a > 0.0 { channel / n / a } else { 0.0 };
            out.push(v.clamp(0.0, 255.0).round() as u8);
        }
        out.push((a * 255.0).round() as u8);
    }
    out
}

// --- Minimal PNG encoder (stored DEFLATE blocks; valid, dependency-free) ---

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

/// Encode straight RGBA pixels as a PNG (8-bit RGBA, no filtering,
/// zlib stream of stored blocks).
pub fn png_bytes(size: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (size * size * 4) as usize, "rgba length");
    // Raw scanlines, each prefixed with filter type 0.
    let stride = (size * 4) as usize;
    let mut raw = Vec::with_capacity((stride + 1) * size as usize);
    for row in 0..size as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[row * stride..(row + 1) * stride]);
    }
    // zlib: header + stored blocks (max 65535 bytes each) + adler32.
    let mut idat = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(block) = chunks.next() {
        idat.push(if chunks.peek().is_none() { 1 } else { 0 });
        idat.extend_from_slice(&(block.len() as u16).to_le_bytes());
        idat.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        idat.extend_from_slice(block);
    }
    idat.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &idat);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Multi-size ICO bytes (PNG-compressed entries, Vista+ style) for the
/// sizes in [`ICO_SIZES`].
pub fn ico_bytes() -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = ICO_SIZES
        .iter()
        .map(|&size| (size, png_bytes(size, &render_rgba(size))))
        .collect();
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    ico.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + images.len() * 16;
    for (size, png) in &images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        ico.push(dim); // width (0 = 256)
        ico.push(dim); // height
        ico.push(0); // palette colors
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // color planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in &images {
        ico.extend_from_slice(png);
    }
    ico
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_lengths_and_alpha() {
        for size in ICO_SIZES {
            let rgba = render_rgba(size);
            assert_eq!(rgba.len(), (size * size * 4) as usize, "size {size}");
            // Corners are transparent (rounded square), center is opaque.
            assert_eq!(rgba[3], 0, "size {size} corner alpha");
            let center = (((size / 2) * size + size / 2) * 4 + 3) as usize;
            assert_eq!(rgba[center], 255, "size {size} center alpha");
        }
    }

    #[test]
    fn png_signature_and_chunks() {
        let png = png_bytes(32, &render_rgba(32));
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn ico_header_and_entries() {
        let ico = ico_bytes();
        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0);
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1);
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        assert_eq!(count, ICO_SIZES.len());
        for (i, &size) in ICO_SIZES.iter().enumerate() {
            let off = 6 + i * 16;
            let dim = if size >= 256 { 0 } else { size as u8 };
            assert_eq!(ico[off], dim, "entry {i} width");
            assert_eq!(ico[off + 1], dim, "entry {i} height");
            assert_eq!(u16::from_le_bytes([ico[off + 6], ico[off + 7]]), 32);
            let bytes = u32::from_le_bytes(ico[off + 8..off + 12].try_into().unwrap()) as usize;
            let data_off = u32::from_le_bytes(ico[off + 12..off + 16].try_into().unwrap()) as usize;
            assert!(data_off + bytes <= ico.len(), "entry {i} bounds");
            // Each entry is a PNG.
            assert_eq!(
                &ico[data_off..data_off + 8],
                &[137, 80, 78, 71, 13, 10, 26, 10],
                "entry {i} png signature"
            );
        }
    }

    /// Dump per-size PNGs to /tmp for composing the preview sheet:
    /// `cargo test -- --ignored dump_icon_pngs`
    #[test]
    #[ignore]
    fn dump_icon_pngs() {
        for size in [16, 24, 32, 48, 64, 128, 256, 512] {
            let png = png_bytes(size, &render_rgba(size));
            std::fs::write(format!("/tmp/routeforgers-icon-{size}.png"), png).unwrap();
        }
    }
}
