//! WebP dekoderi — noldan. RIFF konteyneri: "VP8 " (yöqotişli — video VP8 kalit kadri
//! dekoderi qayta işlatiladi), "VP8L" (yöqotişsiz: prefiks kodlar, LZ77, rang keşi,
//! predictor / rang / yaşilni ayiriş / palitra transformatsiyalari), "VP8X" (kengaytirilgan:
//! ALPH alfa kanali — xom yoki VP8L siqilgan, filtrlar bilan; animatsiyada birinçi kadr).
//! Natija: Image.px yuqori bayti — shaffoflik (255 − alfa), 0 — töla shaffof emas.

use super::Image;
use alloc::vec;
use alloc::vec::Vec;

fn le32(d: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes([*d.get(o)?, *d.get(o + 1)?, *d.get(o + 2)?, *d.get(o + 3)?]) as usize)
}
fn le24(d: &[u8], o: usize) -> Option<usize> {
    Some(*d.get(o)? as usize | (*d.get(o + 1)? as usize) << 8 | (*d.get(o + 2)? as usize) << 16)
}

pub fn is_webp(d: &[u8]) -> bool {
    d.len() >= 16 && &d[..4] == b"RIFF" && &d[8..12] == b"WEBP"
}

/// RIFF böleklari: (nom, mazmun).
fn chunks(d: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut v = Vec::new();
    let mut p = 12;
    while p + 8 <= d.len() {
        let id = [d[p], d[p + 1], d[p + 2], d[p + 3]];
        let Some(n) = le32(d, p + 4) else { break };
        let end = (p + 8).saturating_add(n).min(d.len());
        v.push((id, &d[p + 8..end]));
        p = end + (n & 1);
    }
    v
}

pub fn decode(d: &[u8]) -> Option<Image> {
    if !is_webp(d) {
        return None;
    }
    let cs = chunks(d);
    let mut alph: Option<&[u8]> = None;
    let mut canvas: Option<(usize, usize)> = None;
    for (id, body) in &cs {
        match id {
            b"VP8X" => {
                canvas = Some((le24(body, 4)? + 1, le24(body, 7)? + 1));
            }
            b"ALPH" => alph = Some(body),
            b"VP8 " => {
                let mut img = lossy(body)?;
                if let Some(a) = alph {
                    apply_alpha(&mut img, a);
                }
                return Some(img);
            }
            b"VP8L" => return lossless(body),
            b"ANMF" => {
                // animatsiya: birinçi kadr (16 baytli kadr sarlavhasidan keyin içki böleklar)
                if body.len() > 16 {
                    let mut fake = Vec::with_capacity(body.len() + 12);
                    fake.extend_from_slice(b"RIFF\0\0\0\0WEBP");
                    fake.extend_from_slice(&body[16..]);
                    let fr = decode(&fake)?;
                    let (cw, ch) = canvas.unwrap_or((fr.w, fr.h));
                    let (ox, oy) = (le24(body, 0)? * 2, le24(body, 3)? * 2);
                    if (cw, ch) == (fr.w, fr.h) && ox == 0 && oy == 0 {
                        return Some(fr);
                    }
                    if cw * ch > 40_000_000 {
                        return None;
                    }
                    let mut out = Image { w: cw, h: ch, px: vec![0xff00_0000; cw * ch] };
                    for y in 0..fr.h.min(ch.saturating_sub(oy)) {
                        for x in 0..fr.w.min(cw.saturating_sub(ox)) {
                            out.px[(oy + y) * cw + ox + x] = fr.px[y * fr.w + x];
                        }
                    }
                    return Some(out);
                }
            }
            _ => {}
        }
    }
    None
}

/// Yöqotişli: VP8 kalit kadri → RGB (xroma bilinear).
fn lossy(body: &[u8]) -> Option<Image> {
    let mut dec = crate::video::vp8::Vp8::new();
    dec.decode(body).ok()?;
    let (w, h) = (dec.width(), dec.height());
    if w == 0 || h == 0 {
        return None;
    }
    let yuv = dec.yuv420();
    let (cw, ch) = ((w + 1) / 2, (h + 1) / 2);
    if yuv.len() < w * h + 2 * cw * ch {
        return None;
    }
    let (yp, rest) = yuv.split_at(w * h);
    let (up, vp) = rest.split_at(cw * ch);
    let mut px = Vec::with_capacity(w * h);
    // xroma tanlovi: markazlaşgan bilinear (8.8)
    let samp = |pl: &[u8], x: usize, y: usize| -> i32 {
        let fx = ((x as i32) * 128 - 64).max(0);
        let fy = ((y as i32) * 128 - 64).max(0);
        let (x0, y0) = ((fx >> 8) as usize, (fy >> 8) as usize);
        let (ax, ay) = (fx & 255, fy & 255);
        let x1 = (x0 + 1).min(cw - 1);
        let y1 = (y0 + 1).min(ch - 1);
        let (x0, y0) = (x0.min(cw - 1), y0.min(ch - 1));
        let g = |xx: usize, yy: usize| pl[yy * cw + xx] as i32;
        let top = g(x0, y0) * (256 - ax) + g(x1, y0) * ax;
        let bot = g(x0, y1) * (256 - ax) + g(x1, y1) * ax;
        (top * (256 - ay) + bot * ay + 32768) >> 16
    };
    for r in 0..h {
        for c in 0..w {
            let yv = 298 * (yp[r * w + c] as i32 - 16) + 128;
            let (u, v) = (samp(up, c, r) - 128, samp(vp, c, r) - 128);
            let red = ((yv + 409 * v) >> 8).clamp(0, 255) as u32;
            let green = ((yv - 100 * u - 208 * v) >> 8).clamp(0, 255) as u32;
            let blue = ((yv + 516 * u) >> 8).clamp(0, 255) as u32;
            px.push(red << 16 | green << 8 | blue);
        }
    }
    Some(Image { w, h, px })
}

/// ALPH bölegi: alfa tekisligi (xom yoki VP8L yaşil kanalida), filtr bilan.
fn apply_alpha(img: &mut Image, a: &[u8]) {
    if a.is_empty() {
        return;
    }
    let (w, h) = (img.w, img.h);
    let comp = a[0] & 3;
    let filt = (a[0] >> 2) & 3;
    let mut al: Vec<u8> = match comp {
        0 => a[1..].iter().copied().take(w * h).collect(),
        1 => match vp8l_image(&a[1..], Some((w, h))) {
            Some(argb) => argb.iter().map(|p| (p >> 8) as u8).collect(),
            None => return,
        },
        _ => return,
    };
    if al.len() < w * h {
        return;
    }
    // filtrni yeçiş: 1 — gorizontal, 2 — vertikal, 3 — gradient
    if filt != 0 {
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let pred = if y == 0 && x == 0 {
                    0
                } else if y == 0 {
                    al[i - 1] as i32
                } else if x == 0 {
                    al[i - w] as i32
                } else {
                    match filt {
                        1 => al[i - 1] as i32,
                        2 => al[i - w] as i32,
                        _ => (al[i - 1] as i32 + al[i - w] as i32 - al[i - w - 1] as i32).clamp(0, 255),
                    }
                };
                al[i] = (al[i] as i32 + pred) as u8;
            }
        }
    }
    for (p, &av) in img.px.iter_mut().zip(al.iter()) {
        *p = (*p & 0xffffff) | ((255 - av as u32) << 24);
    }
}

// ---------------- VP8L (yöqotişsiz) ----------------

struct Bits<'a> {
    d: &'a [u8],
    pos: usize, // bit pozitsiyasi
}

impl<'a> Bits<'a> {
    #[inline]
    fn read(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for i in 0..n {
            let byte = *self.d.get(self.pos >> 3)?;
            v |= (((byte >> (self.pos & 7)) & 1) as u32) << i;
            self.pos += 1;
        }
        Some(v)
    }
    #[inline]
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.d.get(self.pos >> 3)?;
        let b = (byte >> (self.pos & 7)) & 1;
        self.pos += 1;
        Some(b as u32)
    }
}

/// Kanonik prefiks kod: tez jadval (8 bit) + sekin yöl.
struct Huff {
    single: Option<u16>,
    count: [u16; 16],
    symbol: Vec<u16>,
}

impl Huff {
    fn build(lens: &[u8]) -> Option<Huff> {
        let nz: Vec<usize> = (0..lens.len()).filter(|&i| lens[i] != 0).collect();
        if nz.is_empty() {
            return Some(Huff { single: Some(0), count: [0; 16], symbol: Vec::new() });
        }
        if nz.len() == 1 {
            return Some(Huff { single: Some(nz[0] as u16), count: [0; 16], symbol: Vec::new() });
        }
        let mut count = [0u16; 16];
        for &l in lens {
            if l > 15 {
                return None;
            }
            count[l as usize] += 1;
        }
        count[0] = 0;
        let mut offs = [0u16; 17];
        for l in 1..16 {
            offs[l + 1] = offs[l] + count[l];
        }
        let mut symbol = vec![0u16; nz.len()];
        for (s, &l) in lens.iter().enumerate() {
            if l != 0 {
                symbol[offs[l as usize] as usize] = s as u16;
                offs[l as usize] += 1;
            }
        }
        Some(Huff { single: None, count, symbol })
    }
    #[inline]
    fn decode(&self, br: &mut Bits) -> Option<u16> {
        if let Some(s) = self.single {
            return Some(s);
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= br.bit()? as i32;
            let c = self.count[len] as i32;
            if code - first < c {
                return self.symbol.get((index + code - first) as usize).copied();
            }
            index += c;
            first += c;
            first <<= 1;
            code <<= 1;
        }
        None
    }
}

const CL_ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

fn read_code(br: &mut Bits, alpha: usize) -> Option<Huff> {
    if br.bit()? == 1 {
        // oddiy kod: 1 yoki 2 belgi
        let n = br.bit()? + 1;
        let first_8 = br.bit()?;
        let s0 = br.read(if first_8 == 1 { 8 } else { 1 })? as usize;
        let mut lens = vec![0u8; alpha.max(s0 + 1)];
        lens[s0] = 1;
        if n == 2 {
            let s1 = br.read(8)? as usize;
            if s1 >= lens.len() {
                lens.resize(s1 + 1, 0);
            }
            lens[s1] = 1;
        }
        return Huff::build(&lens);
    }
    let ncl = br.read(4)? as usize + 4;
    let mut cl = [0u8; 19];
    for &o in CL_ORDER.iter().take(ncl) {
        cl[o] = br.read(3)? as u8;
    }
    let clh = Huff::build(&cl)?;
    let mut max_sym = alpha;
    if br.bit()? == 1 {
        let lb = 2 + 2 * br.read(3)?;
        max_sym = 2 + br.read(lb)? as usize;
        if max_sym > alpha {
            return None;
        }
    }
    let mut lens = vec![0u8; alpha];
    let mut prev = 8u8;
    let mut i = 0;
    while i < alpha {
        if max_sym == 0 {
            break;
        }
        max_sym -= 1;
        let c = clh.decode(br)?;
        match c {
            0..=15 => {
                lens[i] = c as u8;
                if c != 0 {
                    prev = c as u8;
                }
                i += 1;
            }
            16 => {
                let r = 3 + br.read(2)? as usize;
                for _ in 0..r {
                    if i >= alpha {
                        return None;
                    }
                    lens[i] = prev;
                    i += 1;
                }
            }
            17 | 18 => {
                let r = if c == 17 { 3 + br.read(3)? as usize } else { 11 + br.read(7)? as usize };
                i += r;
                if i > alpha {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Huff::build(&lens)
}

/// Bitta prefiks kodlar guruhi: yaşil+uzunlik+keş, qizil, kök, alfa, masofa.
struct Group([Huff; 5]);

fn read_group(br: &mut Bits, cache_bits: u32) -> Option<Group> {
    let csize = if cache_bits > 0 { 1usize << cache_bits } else { 0 };
    let g = read_code(br, 256 + 24 + csize)?;
    let r = read_code(br, 256)?;
    let b = read_code(br, 256)?;
    let a = read_code(br, 256)?;
    let d = read_code(br, 40)?;
    Some(Group([g, r, b, a, d]))
}

const DIST_MAP: [(i8, i8); 120] = [
    (0, 1), (1, 0), (1, 1), (-1, 1), (0, 2), (2, 0), (1, 2), (-1, 2), (2, 1), (-2, 1), (2, 2), (-2, 2), (0, 3), (3, 0), (1, 3), (-1, 3), (3, 1), (-3, 1), (2, 3), (-2, 3),
    (3, 2), (-3, 2), (0, 4), (4, 0), (1, 4), (-1, 4), (4, 1), (-4, 1), (3, 3), (-3, 3), (2, 4), (-2, 4), (4, 2), (-4, 2), (0, 5), (3, 4), (-3, 4), (4, 3), (-4, 3), (5, 0),
    (1, 5), (-1, 5), (5, 1), (-5, 1), (2, 5), (-2, 5), (5, 2), (-5, 2), (4, 4), (-4, 4), (3, 5), (-3, 5), (5, 3), (-5, 3), (0, 6), (6, 0), (1, 6), (-1, 6), (6, 1), (-6, 1),
    (2, 6), (-2, 6), (6, 2), (-6, 2), (4, 5), (-4, 5), (5, 4), (-5, 4), (3, 6), (-3, 6), (6, 3), (-6, 3), (0, 7), (7, 0), (1, 7), (-1, 7), (5, 5), (-5, 5), (7, 1), (-7, 1),
    (4, 6), (-4, 6), (6, 4), (-6, 4), (2, 7), (-2, 7), (7, 2), (-7, 2), (3, 7), (-3, 7), (7, 3), (-7, 3), (5, 6), (-5, 6), (6, 5), (-6, 5), (8, 0), (4, 7), (-4, 7), (7, 4),
    (-7, 4), (8, 1), (8, 2), (6, 6), (-6, 6), (8, 3), (5, 7), (-5, 7), (7, 5), (-7, 5), (8, 4), (6, 7), (-6, 7), (7, 6), (-7, 6), (8, 5), (7, 7), (-7, 7), (8, 6), (8, 7),
];

fn prefix_value(br: &mut Bits, sym: u32) -> Option<usize> {
    if sym < 4 {
        return Some(sym as usize + 1);
    }
    let extra = (sym - 2) >> 1;
    let off = (2 + (sym & 1)) << extra;
    Some((off + br.read(extra)?) as usize + 1)
}

/// Entropiya kodlangan tasvir (`w`×`h`). `top` — asosiy tasvir (meta prefiks kodlari bilan).
fn entropy_image(br: &mut Bits, w: usize, h: usize, top: bool) -> Option<Vec<u32>> {
    let mut cache_bits = 0;
    if br.bit()? == 1 {
        cache_bits = br.read(4)?;
        if !(1..=11).contains(&cache_bits) {
            return None;
        }
    }
    // meta prefiks kodlari (faqat asosiy tasvirda)
    let mut meta: Option<(u32, usize, Vec<u32>)> = None;
    let mut ngroups = 1;
    if top && br.bit()? == 1 {
        let bits = br.read(3)? + 2;
        let mw = (w + (1 << bits) - 1) >> bits;
        let mh = (h + (1 << bits) - 1) >> bits;
        let img = entropy_image(br, mw, mh, false)?;
        for p in &img {
            ngroups = ngroups.max(((p >> 8) & 0xffff) as usize + 1);
        }
        meta = Some((bits, mw, img));
    }
    if ngroups > 4096 {
        return None;
    }
    let mut groups = Vec::with_capacity(ngroups);
    for _ in 0..ngroups {
        groups.push(read_group(br, cache_bits)?);
    }
    let csize = if cache_bits > 0 { 1usize << cache_bits } else { 0 };
    let mut cache = vec![0u32; csize];
    let hash = |c: u32| ((0x1e35_a7bd_u32.wrapping_mul(c)) >> (32 - cache_bits)) as usize;
    let total = w.checked_mul(h)?;
    if total > 40_000_000 {
        return None;
    }
    let mut out: Vec<u32> = Vec::with_capacity(total);
    let mut last_cached = 0usize;
    while out.len() < total {
        let i = out.len();
        let (x, y) = (i % w, i / w);
        let g = match &meta {
            Some((bits, mw, img)) => {
                let k = ((img[(y >> bits) * mw + (x >> bits)] >> 8) & 0xffff) as usize;
                groups.get(k)?
            }
            None => &groups[0],
        };
        let s = g.0[0].decode(br)? as u32;
        if s < 256 {
            let r = g.0[1].decode(br)? as u32;
            let b = g.0[2].decode(br)? as u32;
            let a = g.0[3].decode(br)? as u32;
            out.push(a << 24 | r << 16 | s << 8 | b);
        } else if s < 256 + 24 {
            let len = prefix_value(br, s - 256)?;
            let ds = g.0[4].decode(br)? as u32;
            let dcode = prefix_value(br, ds)?;
            let dist = if dcode > 120 {
                dcode - 120
            } else {
                let (dx, dy) = DIST_MAP[dcode - 1];
                let d = dy as isize * w as isize + dx as isize;
                if d < 1 { 1 } else { d as usize }
            };
            if dist > out.len() {
                return None;
            }
            for _ in 0..len {
                if out.len() >= total {
                    break;
                }
                let p = out[out.len() - dist];
                out.push(p);
            }
        } else {
            let k = (s - 256 - 24) as usize;
            // keşni şu paytgaça yangilab, keyin öqiymiz
            if csize > 0 {
                while last_cached < out.len() {
                    let c = out[last_cached];
                    cache[hash(c)] = c;
                    last_cached += 1;
                }
            }
            out.push(*cache.get(k)?);
        }
        if csize > 0 {
            while last_cached < out.len() {
                let c = out[last_cached];
                cache[hash(c)] = c;
                last_cached += 1;
            }
        }
    }
    Some(out)
}

enum Tr {
    Pred(u32, usize, Vec<u32>),
    Color(u32, usize, Vec<u32>),
    SubGreen,
    Index(usize, Vec<u32>),
}

fn add_px(a: u32, b: u32) -> u32 {
    let ag = (a & 0xff00ff00).wrapping_add(b & 0xff00ff00) & 0xff00ff00;
    let rb = (a & 0x00ff00ff).wrapping_add(b & 0x00ff00ff) & 0x00ff00ff;
    ag | rb
}
fn avg2(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xfefefefe) >> 1).wrapping_add(a & b)
}
fn ch(p: u32, s: u32) -> i32 {
    ((p >> s) & 255) as i32
}
fn select(l: u32, t: u32, tl: u32) -> u32 {
    let pa: i32 = [24, 16, 8, 0].iter().map(|&s| (ch(t, s) - ch(tl, s)).abs()).sum();
    let pl: i32 = [24, 16, 8, 0].iter().map(|&s| (ch(l, s) - ch(tl, s)).abs()).sum();
    if pa < pl { l } else { t }
}
fn clamp_add_sub_full(a: u32, b: u32, c: u32) -> u32 {
    let mut o = 0;
    for s in [24, 16, 8, 0] {
        o |= ((ch(a, s) + ch(b, s) - ch(c, s)).clamp(0, 255) as u32) << s;
    }
    o
}
fn clamp_add_sub_half(a: u32, b: u32) -> u32 {
    let mut o = 0;
    for s in [24, 16, 8, 0] {
        let x = ch(a, s);
        o |= ((x + (x - ch(b, s)) / 2).clamp(0, 255) as u32) << s;
    }
    o
}

fn inv_pred(px: &mut [u32], w: usize, h: usize, bits: u32, bw: usize, data: &[u32]) {
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let p = if y == 0 && x == 0 {
                0xff000000
            } else if y == 0 {
                px[i - 1]
            } else if x == 0 {
                px[i - w]
            } else {
                let mode = (data[(y >> bits) * bw + (x >> bits)] >> 8) & 15;
                let (l, t, tl) = (px[i - 1], px[i - w], px[i - w - 1]);
                // öng çetda: joriy qatorning eng çap pikseli (i - w + 1 == y * w)
                let tr = px[i - w + 1];
                match mode {
                    0 => 0xff000000,
                    1 => l,
                    2 => t,
                    3 => tr,
                    4 => tl,
                    5 => avg2(avg2(l, tr), t),
                    6 => avg2(l, tl),
                    7 => avg2(l, t),
                    8 => avg2(tl, t),
                    9 => avg2(t, tr),
                    10 => avg2(avg2(l, tl), avg2(t, tr)),
                    11 => select(l, t, tl),
                    12 => clamp_add_sub_full(l, t, tl),
                    13 => clamp_add_sub_half(avg2(l, t), tl),
                    _ => 0xff000000,
                }
            };
            px[i] = add_px(px[i], p);
        }
    }
}

fn inv_color(px: &mut [u32], w: usize, bits: u32, bw: usize, data: &[u32]) {
    let delta = |t: i8, c: i8| ((t as i32 * c as i32) >> 5) as i32;
    for (i, p) in px.iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        let m = data[(y >> bits) * bw + (x >> bits)];
        let (g2r, g2b, r2b) = (m as i8, (m >> 8) as i8, (m >> 16) as i8);
        let a = *p >> 24;
        let g = ((*p >> 8) & 255) as i8;
        let mut r = ((*p >> 16) & 255) as i32;
        let mut b = (*p & 255) as i32;
        r = (r + delta(g2r, g)) & 255;
        b = (b + delta(g2b, g)) & 255;
        b = (b + delta(r2b, r as u8 as i8)) & 255;
        *p = a << 24 | (r as u32) << 16 | ((g as u8) as u32) << 8 | b as u32;
    }
}

/// VP8L bitoqimi (sarlavhasiz `dims` bilan — ALPH uçun) → ARGB piksellar.
fn vp8l_image(d: &[u8], dims: Option<(usize, usize)>) -> Option<Vec<u32>> {
    let mut br = Bits { d, pos: 0 };
    let (w, h) = match dims {
        Some(x) => x,
        None => {
            if br.read(8)? != 0x2f {
                return None;
            }
            let w = br.read(14)? as usize + 1;
            let h = br.read(14)? as usize + 1;
            br.read(1)?; // alpha_is_used
            if br.read(3)? != 0 {
                return None;
            }
            (w, h)
        }
    };
    let mut trs: Vec<Tr> = Vec::new();
    let mut xs = w; // palitra transformatsiyasidan keyingi kenglik
    while br.bit()? == 1 {
        if trs.len() >= 4 {
            return None;
        }
        match br.read(2)? {
            t @ (0 | 1) => {
                let bits = br.read(3)? + 2;
                let bw = (xs + (1 << bits) - 1) >> bits;
                let bh = (h + (1 << bits) - 1) >> bits;
                let data = entropy_image(&mut br, bw, bh, false)?;
                trs.push(if t == 0 { Tr::Pred(bits, bw, data) } else { Tr::Color(bits, bw, data) });
            }
            2 => trs.push(Tr::SubGreen),
            _ => {
                let n = br.read(8)? as usize + 1;
                let mut pal = entropy_image(&mut br, n, 1, false)?;
                for i in 1..pal.len() {
                    pal[i] = add_px(pal[i], pal[i - 1]);
                }
                let bits = if n <= 2 { 3 } else if n <= 4 { 2 } else if n <= 16 { 1 } else { 0 };
                xs = (xs + (1 << bits) - 1) >> bits;
                trs.push(Tr::Index(bits, pal));
            }
        }
    }
    let mut px = entropy_image(&mut br, xs, h, true)?;
    let mut cw = xs;
    for t in trs.iter().rev() {
        match t {
            Tr::Pred(bits, bw, data) => inv_pred(&mut px, cw, h, *bits, *bw, data),
            Tr::Color(bits, bw, data) => inv_color(&mut px, cw, *bits, *bw, data),
            Tr::SubGreen => {
                for p in px.iter_mut() {
                    let g = (*p >> 8) & 255;
                    let rb = (*p & 0x00ff00ff).wrapping_add(g << 16 | g) & 0x00ff00ff;
                    *p = (*p & 0xff00ff00) | rb;
                }
            }
            Tr::Index(bits, pal) => {
                let per = 1usize << bits;
                let bpp = 8 >> bits;
                let mask = (1u32 << bpp) - 1;
                let mut out = Vec::with_capacity(w * h);
                for y in 0..h {
                    for x in 0..w {
                        let packed = (px[y * cw + x / per] >> 8) & 255;
                        let idx = (packed >> ((x % per) * bpp)) & mask;
                        out.push(pal.get(idx as usize).copied().unwrap_or(0));
                    }
                }
                px = out;
                cw = w;
            }
        }
    }
    if cw != w {
        return None;
    }
    Some(px)
}

fn lossless(body: &[u8]) -> Option<Image> {
    if body.len() < 5 || body[0] != 0x2f {
        return None;
    }
    let bits = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
    let w = (bits & 0x3fff) as usize + 1;
    let h = ((bits >> 14) & 0x3fff) as usize + 1;
    let argb = vp8l_image(body, None)?;
    let px = argb.iter().map(|&p| (p & 0xffffff) | ((255 - (p >> 24)) << 24)).collect();
    Some(Image { w, h, px })
}
