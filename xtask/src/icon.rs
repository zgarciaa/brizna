//! `cargo xtask icon`: draws the app icon (a prompt chevron followed by a
//! blade of grass standing where the bar cursor would be) and writes
//! `assets/icon/brizna.ico`, plus PNG previews in `target/icon`.
//!
//! Everything is drawn from signed distances with supersampling, and the
//! PNG and ICO files are written by hand, so there is no image dependency.

use std::path::Path;

/// Sizes in the `.ico`: the shell and the taskbar pick from these at every
/// scale (16/20/24/32/40/48 cover 100–300 % small and large icons).
const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 96, 256];

const PLATE_TOP: [f32; 3] = rgb(0x262a32);
const PLATE_BOTTOM: [f32; 3] = rgb(0x111216);
const CHEVRON: [f32; 3] = rgb(0xd8dce4);
const BLADE_BASE: [f32; 3] = rgb(0x5fb35a);
const BLADE_TIP: [f32; 3] = rgb(0xb4ea9f);

const fn rgb(v: u32) -> [f32; 3] {
    [((v >> 16) & 0xff) as f32 / 255.0, ((v >> 8) & 0xff) as f32 / 255.0, (v & 0xff) as f32 / 255.0]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

type P = (f32, f32);

fn seg_dist(p: P, a: P, b: P) -> (f32, f32) {
    let (bax, bay) = (b.0 - a.0, b.1 - a.1);
    let (pax, pay) = (p.0 - a.0, p.1 - a.1);
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    let (dx, dy) = (pax - bax * h, pay - bay * h);
    ((dx * dx + dy * dy).sqrt(), h)
}

fn rounded_rect(p: P, lo: f32, hi: f32, r: f32) -> f32 {
    let c = (lo + hi) / 2.0;
    let half = (hi - lo) / 2.0 - r;
    let qx = (p.0 - c).abs() - half;
    let qy = (p.1 - c).abs() - half;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// The icon at one pixel size: the geometry is in units of the canvas, and
/// stroke widths have a floor in pixels so the small sizes stay legible.
struct Icon {
    size: f32,
    margin: f32,
    radius: f32,
    border: f32,
    chevron: [P; 3],
    chevron_hw: f32,
    blade: Vec<(P, f32)>,
    cut: f32,
}

impl Icon {
    fn new(size: u32) -> Self {
        let s = size as f32;
        let px = 1.0 / s;
        let small = size <= 24;
        let margin = if small { 0.0 } else { 1.0 / 32.0 };
        let chevron_hw = (0.048f32).max(0.95 * px);
        // Small sizes get a slightly larger, simpler glyph.
        // The blade's curve starts below `cut`, where it is cut flat like
        // the foot of a bar cursor.
        let (chevron, blade_pts, blade_w, cut) = if small {
            ([(0.22, 0.31), (0.46, 0.50), (0.22, 0.69)], [(0.65, 0.86), (0.64, 0.46), (0.82, 0.17)], 0.075f32, 0.79)
        } else {
            ([(0.25, 0.34), (0.45, 0.50), (0.25, 0.66)], [(0.61, 0.82), (0.60, 0.46), (0.79, 0.22)], 0.060f32, 0.75)
        };
        let blade_w = blade_w.max(1.0 * px);
        let n = 64;
        let blade = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let [p0, p1, p2] = blade_pts;
                let u = 1.0 - t;
                let p = (
                    u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0,
                    u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1,
                );
                // Widest at the base, then a long taper to a point.
                let w = blade_w * (1.0 - t).powf(0.85);
                (p, w)
            })
            .collect();
        Icon {
            size: s,
            margin,
            radius: if small { 0.20 } else { 0.22 },
            border: (1.0f32).max(s / 128.0) * px,
            chevron,
            chevron_hw,
            blade,
            cut,
        }
    }

    /// Straight RGBA of one sample point.
    fn sample(&self, p: P) -> [f32; 4] {
        let plate = rounded_rect(p, self.margin, 1.0 - self.margin, self.radius * (1.0 - 2.0 * self.margin));
        if plate > 0.0 {
            return [0.0; 4];
        }
        let ty = ((p.1 - self.margin) / (1.0 - 2.0 * self.margin)).clamp(0.0, 1.0);
        let mut c = lerp3(PLATE_TOP, PLATE_BOTTOM, ty);
        // A faint inner rim so the plate reads on a dark taskbar.
        if plate > -self.border {
            c = lerp3(c, [1.0; 3], 0.10 - 0.06 * ty);
        }
        let [a, b, d] = self.chevron;
        let dc = seg_dist(p, a, b).0.min(seg_dist(p, b, d).0) - self.chevron_hw;
        if dc <= 0.0 {
            c = CHEVRON;
        }
        let mut best = f32::MAX;
        let mut t_best = 0.0;
        let n = self.blade.len() - 1;
        for i in 0..n {
            let ((pa, ra), (pb, rb)) = (self.blade[i], self.blade[i + 1]);
            let (dist, h) = seg_dist(p, pa, pb);
            let d = dist - (ra + (rb - ra) * h);
            if d < best {
                best = d;
                t_best = (i as f32 + h) / n as f32;
            }
        }
        if best <= 0.0 && p.1 <= self.cut {
            c = lerp3(BLADE_BASE, BLADE_TIP, t_best.powf(0.8));
        }
        [c[0], c[1], c[2], 1.0]
    }

    /// Straight RGBA8, top-down rows.
    fn render(&self) -> Vec<u8> {
        let s = self.size as usize;
        let ss = if s >= 128 { 5 } else { 10 };
        let mut out = vec![0u8; s * s * 4];
        for y in 0..s {
            for x in 0..s {
                let mut acc = [0.0f32; 4];
                for sy in 0..ss {
                    for sx in 0..ss {
                        let p = (
                            (x as f32 + (sx as f32 + 0.5) / ss as f32) / self.size,
                            (y as f32 + (sy as f32 + 0.5) / ss as f32) / self.size,
                        );
                        let c = self.sample(p);
                        for k in 0..3 {
                            acc[k] += c[k] * c[3];
                        }
                        acc[3] += c[3];
                    }
                }
                let n = (ss * ss) as f32;
                let a = acc[3] / n;
                let o = (y * s + x) * 4;
                for k in 0..3 {
                    let v = if acc[3] > 0.0 { acc[k] / acc[3] } else { 0.0 };
                    out[o + k] = (v * 255.0 + 0.5) as u8;
                }
                out[o + 3] = (a * 255.0 + 0.5) as u8;
            }
        }
        out
    }
}

// --- PNG ---------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, n: u32) {
        self.acc |= v << self.n;
        self.n += n;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// A Huffman code, most significant bit first.
    fn code(&mut self, code: u32, n: u32) {
        self.put(code.reverse_bits() >> (32 - n), n);
    }
    fn lit(&mut self, v: u32) {
        match v {
            0..=143 => self.code(0x30 + v, 8),
            144..=255 => self.code(0x190 + v - 144, 9),
            256..=279 => self.code(v - 256, 7),
            _ => self.code(0xc0 + v - 280, 8),
        }
    }
}

/// zlib stream with one fixed-Huffman block whose only matches are runs
/// (distance 1): enough for the flat areas of a filtered icon.
fn zlib(data: &[u8]) -> Vec<u8> {
    const BASE: [u32; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227,
        258,
    ];
    const EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    let mut b = Bits { out: vec![0x78, 0x01], acc: 0, n: 0 };
    b.put(1, 1); // BFINAL
    b.put(1, 2); // fixed Huffman
    let mut i = 0;
    while i < data.len() {
        let mut run = 0;
        if i > 0 {
            while run < 258 && i + run < data.len() && data[i + run] == data[i - 1] {
                run += 1;
            }
        }
        if run >= 3 {
            let k = BASE.iter().rposition(|&l| l as usize <= run).unwrap();
            b.lit(257 + k as u32);
            b.put(run as u32 - BASE[k], EXTRA[k]);
            b.code(0, 5); // distance code 0: distance 1
            i += run;
        } else {
            b.lit(data[i] as u32);
            i += 1;
        }
    }
    b.lit(256);
    if b.n > 0 {
        b.out.push(b.acc as u8);
    }
    let (mut s1, mut s2) = (1u32, 0u32);
    for &x in data {
        s1 = (s1 + x as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    b.out.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
    b.out
}

fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = w as usize * 4;
    let mut raw = Vec::with_capacity((stride + 1) * h as usize);
    for row in rgba.chunks_exact(stride) {
        raw.push(1); // Sub filter
        for i in 0..stride {
            raw.push(row[i].wrapping_sub(if i >= 4 { row[i - 4] } else { 0 }));
        }
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &zlib(&raw));
    chunk(b"IEND", &[]);
    out
}

// --- ICO ---------------------------------------------------------------

/// A 32-bit DIB icon image: bottom-up BGRA, then an all-zero AND mask.
fn dib(s: u32, rgba: &[u8]) -> Vec<u8> {
    let mask_row = s.div_ceil(32) * 4;
    let mut out = Vec::new();
    for v in [40u32, s, s * 2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, s * s * 4 + mask_row * s, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for row in rgba.chunks_exact(s as usize * 4).rev() {
        for px in row.as_chunks::<4>().0 {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    out.resize(out.len() + (mask_row * s) as usize, 0);
    out
}

fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    let blobs: Vec<Vec<u8>> =
        images.iter().map(|(s, px)| if *s >= 256 { png(*s, *s, px) } else { dib(*s, px) }).collect();
    for ((s, _), blob) in images.iter().zip(&blobs) {
        let d = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += blob.len() as u32;
    }
    for blob in blobs {
        out.extend_from_slice(&blob);
    }
    out
}

// --- Preview sheet -----------------------------------------------------

/// Every size on a dark and on a light background, the small ones also
/// magnified with nearest-neighbor so their pixels can be judged.
fn sheet(images: &[(u32, Vec<u8>)]) -> (u32, u32, Vec<u8>) {
    let (w, h) = (1200u32, 760u32);
    let mut px = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let bg: [u8; 3] = if x < w / 2 { [0x20, 0x20, 0x20] } else { [0xf3, 0xf3, 0xf3] };
            let o = ((y * w + x) * 4) as usize;
            px[o..o + 4].copy_from_slice(&[bg[0], bg[1], bg[2], 255]);
        }
    }
    let mut blit = |img: &(u32, Vec<u8>), x0: u32, y0: u32, zoom: u32| {
        let s = img.0;
        for y in 0..s * zoom {
            for x in 0..s * zoom {
                let si = (((y / zoom) * s + x / zoom) * 4) as usize;
                let a = img.1[si + 3] as u32;
                let o = (((y0 + y) * w + x0 + x) * 4) as usize;
                for k in 0..3 {
                    px[o + k] = ((img.1[si + k] as u32 * a + px[o + k] as u32 * (255 - a) + 127) / 255) as u8;
                }
            }
        }
    };
    let get = |s: u32| images.iter().find(|i| i.0 == s).unwrap();
    for half in 0..2 {
        let x0 = half * w / 2 + 24;
        blit(get(256), x0, 24, 1);
        let mut x = x0 + 280;
        for s in [16u32, 20, 24, 32, 40, 48] {
            blit(get(s), x, 40, 1);
            x += s + 12;
        }
        blit(get(64), x0 + 280, 120, 1);
        blit(get(96), x0 + 360, 120, 1);
        let mut x = x0;
        for (s, z) in [(16u32, 8u32), (24, 6), (32, 5)] {
            blit(get(s), x, 300, z);
            x += s * z + 16;
        }
    }
    (w, h, px)
}

pub fn icon() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let images: Vec<(u32, Vec<u8>)> = SIZES.iter().map(|&s| (s, Icon::new(s).render())).collect();
    let ico_path = root.join("assets").join("icon").join("brizna.ico");
    std::fs::create_dir_all(ico_path.parent().unwrap()).map_err(|e| e.to_string())?;
    let bytes = ico(&images);
    std::fs::write(&ico_path, &bytes).map_err(|e| format!("{}: {e}", ico_path.display()))?;
    println!("{} ({} bytes)", ico_path.display(), bytes.len());
    let dir = root.join("target").join("icon");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for (s, px) in &images {
        std::fs::write(dir.join(format!("brizna-{s}.png")), png(*s, *s, px)).map_err(|e| e.to_string())?;
    }
    let (w, h, px) = sheet(&images);
    let sheet_path = dir.join("sheet.png");
    std::fs::write(&sheet_path, png(w, h, &px)).map_err(|e| e.to_string())?;
    println!("{}", sheet_path.display());
    Ok(())
}
