//! JPEG dekoderi — noldan: baseline (SOF0/1) va progressiv (SOF2).
//! DQT/DHT/SOF/SOS/DRI, DC/AC Huffman, spektral tanlaş va ketma-ket yaqinlaşiş
//! (progressiv skanlar, EOB run), dekvantlaş, teskari zigzag, IDCT (8x8),
//! YCbCr→RGB, xroma upsampling (replikatsiya).

use super::{rgb, Image};
use alloc::vec::Vec;

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61,
    54, 47, 55, 62, 63,
];

#[derive(Default, Clone)]
struct Huff {
    count: [u16; 17],
    symbol: Vec<u8>,
}

impl Huff {
    fn decode(&self, br: &mut BitReader) -> Option<u8> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=16 {
            code |= br.bit()? as i32;
            let count = self.count[len] as i32;
            if code - first < count {
                return self.symbol.get((index + code - first) as usize).copied();
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        None
    }
}

struct BitReader<'a> {
    d: &'a [u8],
    pos: usize,
    cur: u32,
    bits: u32,
    marker: u8,
}

impl<'a> BitReader<'a> {
    fn new(d: &'a [u8], pos: usize) -> Self {
        BitReader { d, pos, cur: 0, bits: 0, marker: 0 }
    }
    /// Bitta bit (MSB-first), bayt-stuffing (0xFF00) bilan.
    fn bit(&mut self) -> Option<u32> {
        if self.bits == 0 {
            if self.marker != 0 {
                self.cur = 0;
                self.bits = 8;
                self.bits -= 1;
                return Some(0);
            }
            if self.pos >= self.d.len() {
                return None;
            }
            let mut b = self.d[self.pos];
            self.pos += 1;
            if b == 0xff {
                let n = *self.d.get(self.pos)?;
                if n == 0 {
                    self.pos += 1; // stuffed
                } else {
                    // marker (RST yoki keyingi segment): undan keyin nollar beramiz,
                    // pozitsiya markerda qoladi
                    self.marker = n;
                    self.pos -= 1;
                    b = 0;
                }
            }
            self.cur = b as u32;
            self.bits = 8;
        }
        self.bits -= 1;
        Some((self.cur >> self.bits) & 1)
    }
    fn receive(&mut self, n: u32) -> Option<i32> {
        if n > 16 {
            return None; // buzilgan fayl
        }
        let mut v = 0i32;
        for _ in 0..n {
            v = (v << 1) | self.bit()? as i32;
        }
        Some(v)
    }
    fn restart(&mut self) {
        self.bits = 0;
        self.marker = 0;
        // RSTn markerini ötkazamiz
        if self.pos + 1 < self.d.len() && self.d[self.pos] == 0xff && (0xd0..=0xd7).contains(&self.d[self.pos + 1]) {
            self.pos += 2;
        }
    }
}

fn extend(v: i32, n: u32) -> i32 {
    if n == 0 || n > 16 {
        0
    } else if v < (1 << (n - 1)) {
        v - (1 << n) + 1
    } else {
        v
    }
}

#[derive(Default, Clone)]
struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize, // kvant jadvali
    td: usize, // DC Huffman
    ta: usize, // AC Huffman
    pred: i32,
    plane: Vec<u8>,
    pw: usize,
    ph: usize,
    /// Koeffitsientlar (tabiiy tartibda, dekvantlanmagan): bw*bh blok × 64
    coef: Vec<i16>,
    /// Bloklar soni (MCU töldirişi bilan)
    bw: usize,
    bh: usize,
}

fn idct8x8(blk: &mut [f32; 64]) {
    // Oldindan hisoblangan kosinuslar
    // s[x][u] = C(u)*cos((2x+1)*u*pi/16)/2
    const C: [[f32; 8]; 8] = cos_table();
    let mut tmp = [0f32; 64];
    // Qatorlar
    for y in 0..8 {
        for x in 0..8 {
            let mut s = 0f32;
            for u in 0..8 {
                s += C[x][u] * blk[y * 8 + u];
            }
            tmp[y * 8 + x] = s;
        }
    }
    // Ustunlar
    for x in 0..8 {
        for y in 0..8 {
            let mut s = 0f32;
            for u in 0..8 {
                s += C[y][u] * tmp[u * 8 + x];
            }
            blk[y * 8 + x] = s;
        }
    }
}

const fn cos_table() -> [[f32; 8]; 8] {
    // const kontekstda f32 cos yöq — qoʻlda hisoblangan qiymatlar (cos(k*pi/16)).
    // c[k] = cos(k*pi/16)
    let c: [f32; 9] = [
        1.0, 0.98078528, 0.92387953, 0.83146961, 0.70710678, 0.55557023, 0.38268343, 0.19509032, 0.0,
    ];
    let mut t = [[0f32; 8]; 8];
    let mut x = 0;
    while x < 8 {
        let mut u = 0;
        while u < 8 {
            // cos((2x+1)*u*pi/16): (2x+1)*u ni 0..31 ga keltirib, c[] va işoradan foydalanamiz
            let k = ((2 * x + 1) * u) % 32;
            let (idx, sign) = if k <= 8 {
                (k, 1.0)
            } else if k <= 16 {
                (16 - k, -1.0)
            } else if k <= 24 {
                (k - 16, -1.0)
            } else {
                (32 - k, 1.0)
            };
            let cu = if u == 0 { 0.70710678f32 } else { 1.0 };
            t[x][u] = sign * c[idx] * cu * 0.5;
            u += 1;
        }
        x += 1;
    }
    t
}

pub fn decode(d: &[u8]) -> Option<Image> {
    if d.len() < 4 || d[0] != 0xff || d[1] != 0xd8 {
        return None;
    }
    let mut pos = 2;
    let mut qtab: [[u16; 64]; 4] = [[0; 64]; 4];
    let mut hdc: [Huff; 4] = Default::default();
    let mut hac: [Huff; 4] = Default::default();
    let (mut width, mut height) = (0usize, 0usize);
    let mut comps: Vec<Comp> = Vec::new();
    let mut restart_interval = 0usize;
    let mut progressive = false;
    let (mut max_h, mut max_v) = (1usize, 1usize);
    let mut scans = 0usize;

    while pos + 4 <= d.len() {
        if d[pos] != 0xff {
            pos += 1;
            continue;
        }
        let marker = d[pos + 1];
        pos += 2;
        if marker == 0xd9 {
            break; // EOI
        }
        if (0xd0..=0xd7).contains(&marker) || marker == 0x01 || marker == 0xff {
            if marker == 0xff {
                pos -= 1; // töldiruvçi 0xFF
            }
            continue;
        }
        let seg_len = ((d[pos] as usize) << 8 | d[pos + 1] as usize).max(2);
        let seg = &d[pos + 2..(pos + seg_len).min(d.len())];
        match marker {
            0xdb => {
                // DQT
                let mut p = 0;
                while p < seg.len() {
                    let prec = seg[p] >> 4;
                    let id = (seg[p] & 15) as usize;
                    p += 1;
                    if id >= 4 {
                        return None;
                    }
                    for i in 0..64 {
                        qtab[id][i] = if prec == 0 {
                            let v = *seg.get(p)? as u16;
                            p += 1;
                            v
                        } else {
                            let v = (*seg.get(p)? as u16) << 8 | *seg.get(p + 1)? as u16;
                            p += 2;
                            v
                        };
                    }
                }
            }
            0xc0 | 0xc1 | 0xc2 => {
                // SOF0/1 (baseline/kengaytirilgan), SOF2 (progressiv)
                if seg.len() < 6 || !comps.is_empty() {
                    return None;
                }
                progressive = marker == 0xc2;
                height = (seg[1] as usize) << 8 | seg[2] as usize;
                width = (seg[3] as usize) << 8 | seg[4] as usize;
                let nc = seg[5] as usize;
                if nc == 0 || nc > 4 || nc == 2 || width == 0 || height == 0 || width > 8192 || height > 8192 || width * height > 24_000_000 {
                    return None;
                }
                if seg.len() < 6 + nc * 3 {
                    return None;
                }
                for i in 0..nc {
                    let o = 6 + i * 3;
                    let (h, v) = ((seg[o + 1] >> 4) as usize, (seg[o + 1] & 15) as usize);
                    if !(1..=4).contains(&h) || !(1..=4).contains(&v) {
                        return None;
                    }
                    comps.push(Comp { id: seg[o], h, v, tq: (seg[o + 2] & 3) as usize, ..Default::default() });
                }
                max_h = comps.iter().map(|c| c.h).max()?;
                max_v = comps.iter().map(|c| c.v).max()?;
                let mcus_x = width.div_ceil(8 * max_h);
                let mcus_y = height.div_ceil(8 * max_v);
                for c in comps.iter_mut() {
                    c.bw = mcus_x * c.h;
                    c.bh = mcus_y * c.v;
                    c.coef = alloc::vec![0i16; c.bw * c.bh * 64];
                }
            }
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return None, // lossless / arifmetik — qöllanmaydi
            0xc4 => {
                // DHT
                let mut p = 0;
                while p < seg.len() {
                    let class = seg[p] >> 4;
                    let id = (seg[p] & 15) as usize;
                    p += 1;
                    if id >= 4 || p + 16 > seg.len() {
                        return None;
                    }
                    let mut h = Huff::default();
                    let mut total = 0usize;
                    for l in 1..=16 {
                        h.count[l] = seg[p] as u16;
                        total += seg[p] as usize;
                        p += 1;
                    }
                    for _ in 0..total {
                        h.symbol.push(*seg.get(p)?);
                        p += 1;
                    }
                    if class == 0 {
                        hdc[id] = h;
                    } else {
                        hac[id] = h;
                    }
                }
            }
            0xdd => {
                if seg.len() >= 2 {
                    restart_interval = (seg[0] as usize) << 8 | seg[1] as usize;
                }
            }
            0xda => {
                // SOS
                if comps.is_empty() || seg.is_empty() {
                    return None;
                }
                let ns = seg[0] as usize;
                if ns == 0 || ns > 4 || seg.len() < 1 + ns * 2 + 3 {
                    return None;
                }
                let mut sc: Vec<usize> = Vec::new();
                for i in 0..ns {
                    let cid = seg[1 + i * 2];
                    let t = seg[2 + i * 2];
                    let ci = comps.iter().position(|c| c.id == cid)?;
                    comps[ci].td = (t >> 4) as usize & 3;
                    comps[ci].ta = (t & 15) as usize & 3;
                    sc.push(ci);
                }
                let o = 1 + ns * 2;
                let (ss, se, ah, al) = (seg[o] as usize, seg[o + 1] as usize, (seg[o + 2] >> 4) as u32, (seg[o + 2] & 15) as u32);
                let (ss, se) = if progressive { (ss.min(63), se.min(63)) } else { (0, 63) };
                if ss > se || (progressive && ss == 0 && se != 0) {
                    return None;
                }
                let scan_start = pos + seg_len;
                let sp = ScanParams { progressive, ss, se, ah, al, restart_interval, max_h, max_v, width, height };
                // Buzilgan skan — shu paytgaça yığilganini körsatamiz (progressivda qisman rasm)
                let ok = decode_scan(d, scan_start, &mut comps, &sc, &hdc, &hac, &sp).is_some();
                scans += 1;
                if !ok && !progressive {
                    return None;
                }
                // Keyingi markerni (RST dan boşqa) qidiramiz
                let mut p = scan_start;
                while p + 1 < d.len() {
                    if d[p] == 0xff && d[p + 1] != 0 && !(0xd0..=0xd7).contains(&d[p + 1]) {
                        break;
                    }
                    p += 1;
                }
                pos = p;
                if !ok {
                    break;
                }
                continue;
            }
            _ => {}
        }
        pos += seg_len;
    }
    if scans == 0 || comps.is_empty() {
        return None;
    }
    finish(width, height, &mut comps, &qtab, max_h, max_v)
}

struct ScanParams {
    progressive: bool,
    ss: usize,
    se: usize,
    ah: u32,
    al: u32,
    restart_interval: usize,
    max_h: usize,
    max_v: usize,
    width: usize,
    height: usize,
}

/// Bitta skanni koeffitsientlarga yozadi (baseline yoki progressiv).
fn decode_scan(d: &[u8], start: usize, comps: &mut [Comp], sc: &[usize], hdc: &[Huff; 4], hac: &[Huff; 4], sp: &ScanParams) -> Option<()> {
    let mut br = BitReader::new(d, start);
    let mut eobrun = 0u32;
    for &ci in sc {
        comps[ci].pred = 0;
    }
    let mut count = 0usize;
    let restart = |br: &mut BitReader, comps: &mut [Comp], eobrun: &mut u32, count: &mut usize| {
        if sp.restart_interval != 0 && *count != 0 && *count % sp.restart_interval == 0 {
            br.restart();
            for &ci in sc {
                comps[ci].pred = 0;
            }
            *eobrun = 0;
        }
        *count += 1;
    };
    if sc.len() == 1 {
        // Interleave qilinmagan: komponentning haqiqiy bloklari böyiça
        let ci = sc[0];
        let (cw, ch) = {
            let c = &comps[ci];
            (sp_w(c, sp) / 8, sp_h(c, sp) / 8)
        };
        for by in 0..ch {
            for bx in 0..cw {
                restart(&mut br, comps, &mut eobrun, &mut count);
                block(&mut br, &mut comps[ci], bx, by, hdc, hac, sp, &mut eobrun)?;
            }
        }
    } else {
        let mcus_x = comps[0].bw / comps[0].h;
        let mcus_y = comps[0].bh / comps[0].v;
        for my in 0..mcus_y {
            for mx in 0..mcus_x {
                restart(&mut br, comps, &mut eobrun, &mut count);
                for &ci in sc {
                    let (h, v) = (comps[ci].h, comps[ci].v);
                    for yy in 0..v {
                        for xx in 0..h {
                            block(&mut br, &mut comps[ci], mx * h + xx, my * v + yy, hdc, hac, sp, &mut eobrun)?;
                        }
                    }
                }
            }
        }
    }
    Some(())
}

/// Interleave qilinmagan skandagi bloklar soni: ceil(ceil(width*h/max_h)/8).
fn sp_w(c: &Comp, sp: &ScanParams) -> usize {
    (sp.width * c.h).div_ceil(sp.max_h).div_ceil(8).min(c.bw) * 8
}
fn sp_h(c: &Comp, sp: &ScanParams) -> usize {
    (sp.height * c.v).div_ceil(sp.max_v).div_ceil(8).min(c.bh) * 8
}

#[allow(clippy::too_many_arguments)]
fn block(br: &mut BitReader, c: &mut Comp, bx: usize, by: usize, hdc: &[Huff; 4], hac: &[Huff; 4], sp: &ScanParams, eobrun: &mut u32) -> Option<()> {
    if bx >= c.bw || by >= c.bh {
        return Some(());
    }
    let off = (by * c.bw + bx) * 64;
    let coef = &mut c.coef[off..off + 64];
    if !sp.progressive {
        // Baseline: DC + barça AC
        let t = hdc[c.td].decode(br)? as u32;
        let diff = extend(br.receive(t)?, t);
        c.pred = c.pred.wrapping_add(diff);
        coef[0] = c.pred as i16;
        let mut k = 1;
        while k < 64 {
            let rs = hac[c.ta].decode(br)?;
            let r = (rs >> 4) as usize;
            let s = (rs & 15) as u32;
            if s == 0 {
                if r == 15 {
                    k += 16;
                    continue;
                }
                break;
            }
            k += r;
            if k >= 64 {
                break;
            }
            coef[ZIGZAG[k]] = extend(br.receive(s)?, s) as i16;
            k += 1;
        }
        return Some(());
    }
    if sp.ss == 0 {
        // DC skan
        if sp.ah == 0 {
            let t = hdc[c.td].decode(br)? as u32;
            let diff = extend(br.receive(t)?, t);
            c.pred = c.pred.wrapping_add(diff);
            coef[0] = c.pred.wrapping_shl(sp.al) as i16;
        } else if br.bit()? == 1 {
            coef[0] |= 1i32.wrapping_shl(sp.al.min(15)) as i16;
        }
        return Some(());
    }
    let ac = &hac[c.ta];
    if sp.ah == 0 {
        // AC birinçi ötiş
        if *eobrun > 0 {
            *eobrun -= 1;
            return Some(());
        }
        let mut k = sp.ss;
        while k <= sp.se {
            let rs = ac.decode(br)?;
            let r = (rs >> 4) as u32;
            let s = (rs & 15) as u32;
            if s == 0 {
                if r < 15 {
                    *eobrun = (1 << r) - 1;
                    if r > 0 {
                        *eobrun += br.receive(r)? as u32;
                    }
                    break;
                }
                k += 16;
            } else {
                k += r as usize;
                if k > 63 {
                    break;
                }
                coef[ZIGZAG[k]] = extend(br.receive(s)?, s).wrapping_shl(sp.al) as i16;
                k += 1;
            }
        }
        return Some(());
    }
    // AC aniqlaştiriş (refinement)
    let bit = 1i32.wrapping_shl(sp.al.min(14)) as i16;
    let refine = |br: &mut BitReader, p: &mut i16| -> Option<()> {
        if br.bit()? == 1 && (*p & bit) == 0 {
            if *p > 0 {
                *p = p.wrapping_add(bit);
            } else {
                *p = p.wrapping_sub(bit);
            }
        }
        Some(())
    };
    let mut k = sp.ss;
    if *eobrun > 0 {
        *eobrun -= 1;
        while k <= sp.se {
            let z = ZIGZAG[k];
            if coef[z] != 0 {
                refine(br, &mut coef[z])?;
            }
            k += 1;
        }
        return Some(());
    }
    while k <= sp.se {
        let rs = ac.decode(br)?;
        let mut r = (rs >> 4) as i32;
        let s = (rs & 15) as u32;
        let mut val = 0i16;
        if s == 0 {
            if r < 15 {
                *eobrun = (1 << r) - 1;
                if r > 0 {
                    *eobrun += br.receive(r as u32)? as u32;
                }
                r = 64; // blok oxirigaça faqat aniqlaştiriş
            }
        } else {
            val = if br.bit()? == 1 { bit } else { -bit };
        }
        while k <= sp.se {
            let z = ZIGZAG[k];
            k += 1;
            if coef[z] != 0 {
                refine(br, &mut coef[z])?;
            } else {
                if r == 0 {
                    coef[z] = val;
                    break;
                }
                r -= 1;
            }
        }
    }
    Some(())
}

/// Dekvantlaş + IDCT + rang.
fn finish(width: usize, height: usize, comps: &mut [Comp], qtab: &[[u16; 64]; 4], max_h: usize, max_v: usize) -> Option<Image> {
    for c in comps.iter_mut() {
        c.pw = c.bw * 8;
        c.ph = c.bh * 8;
        c.plane = alloc::vec![0u8; c.pw * c.ph];
        let q = &qtab[c.tq];
        for by in 0..c.bh {
            for bx in 0..c.bw {
                let off = (by * c.bw + bx) * 64;
                let mut blk = [0f32; 64];
                for k in 0..64 {
                    let z = ZIGZAG[k];
                    blk[z] = c.coef[off + z] as f32 * q[k] as f32;
                }
                idct8x8(&mut blk);
                for yy in 0..8 {
                    let row = (by * 8 + yy) * c.pw + bx * 8;
                    for xx in 0..8 {
                        c.plane[row + xx] = (blk[yy * 8 + xx] + 128.0).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
        c.coef = Vec::new();
    }
    let mut img = Image::new(width, height);
    let ncomp = comps.len();
    for y in 0..height {
        for x in 0..width {
            if ncomp == 1 {
                let g = sample_comp(&comps[0], x, y, max_h, max_v);
                img.px[y * width + x] = rgb(g, g, g);
            } else if ncomp == 3 {
                let yy = sample_comp(&comps[0], x, y, max_h, max_v) as f32;
                let cb = sample_comp(&comps[1], x, y, max_h, max_v) as f32 - 128.0;
                let cr = sample_comp(&comps[2], x, y, max_h, max_v) as f32 - 128.0;
                let r = (yy + 1.402 * cr).clamp(0.0, 255.0) as u8;
                let g = (yy - 0.344136 * cb - 0.714136 * cr).clamp(0.0, 255.0) as u8;
                let b = (yy + 1.772 * cb).clamp(0.0, 255.0) as u8;
                img.px[y * width + x] = rgb(r, g, b);
            } else {
                // CMYK (Adobe, odatda teskari): oddiy aylantiriş
                let c = sample_comp(&comps[0], x, y, max_h, max_v) as u32;
                let m = sample_comp(&comps[1], x, y, max_h, max_v) as u32;
                let yv = sample_comp(&comps[2], x, y, max_h, max_v) as u32;
                let k = sample_comp(&comps[3], x, y, max_h, max_v) as u32;
                img.px[y * width + x] = rgb((c * k / 255) as u8, (m * k / 255) as u8, (yv * k / 255) as u8);
            }
        }
    }
    Some(img)
}

fn sample_comp(c: &Comp, x: usize, y: usize, max_h: usize, max_v: usize) -> u8 {
    if c.h == max_h && c.v == max_v {
        return c.plane.get(y.min(c.ph.saturating_sub(1)) * c.pw + x.min(c.pw.saturating_sub(1))).copied().unwrap_or(0);
    }
    // Xroma: markazga joylaşgan bilinear upsampling (8.8 qayd nuqta)
    let fx = (((2 * x + 1) * c.h * 128) / max_h) as i32 - 128;
    let fy = (((2 * y + 1) * c.v * 128) / max_v) as i32 - 128;
    let (fx, fy) = (fx.max(0), fy.max(0));
    let (x0, y0) = ((fx >> 8) as usize, (fy >> 8) as usize);
    let (ax, ay) = ((fx & 255) as u32, (fy & 255) as u32);
    let mx = c.pw.saturating_sub(1);
    let my = c.ph.saturating_sub(1);
    let (x0, x1) = (x0.min(mx), (x0 + 1).min(mx));
    let (y0, y1) = (y0.min(my), (y0 + 1).min(my));
    let g = |xx: usize, yy: usize| c.plane.get(yy * c.pw + xx).copied().unwrap_or(0) as u32;
    let top = g(x0, y0) * (256 - ax) + g(x1, y0) * ax;
    let bot = g(x0, y1) * (256 - ax) + g(x1, y1) * ax;
    ((top * (256 - ay) + bot * ay + 32768) >> 16) as u8
}
