//! JSON: tekşiruvçi tahlilçi va brauzer uçun chiroyli (rangli, çekinişli) körinis.

use alloc::string::String;
use alloc::vec::Vec;

pub enum J {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

const MAX_DEPTH: usize = 64;

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn err(&self, m: &str) -> String {
        // qator va ustun raqami
        let upto = &self.b[..self.i.min(self.b.len())];
        let line = upto.iter().filter(|&&c| c == b'\n').count() + 1;
        let col = upto.iter().rev().take_while(|&&c| c != b'\n').count() + 1;
        alloc::format!("{} ({}-qator, {}-ustun)", m, line, col)
    }
    fn lit(&mut self, w: &str, v: J) -> Result<J, String> {
        if self.b[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Ok(v)
        } else {
            Err(self.err("notanish qiymat"))
        }
    }
    fn val(&mut self, depth: usize) -> Result<J, String> {
        if depth > MAX_DEPTH {
            return Err(self.err("juda çuqur ichma-ich"));
        }
        self.ws();
        match self.b.get(self.i) {
            None => Err(self.err("kutilmagan oxir")),
            Some(b'n') => self.lit("null", J::Null),
            Some(b't') => self.lit("true", J::Bool(true)),
            Some(b'f') => self.lit("false", J::Bool(false)),
            Some(b'"') => Ok(J::Str(self.string()?)),
            Some(b'[') => {
                self.i += 1;
                let mut v = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(J::Arr(v));
                }
                loop {
                    v.push(self.val(depth + 1)?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(J::Arr(v));
                        }
                        _ => return Err(self.err("',' yoki ']' kutilgan")),
                    }
                }
            }
            Some(b'{') => {
                self.i += 1;
                let mut v = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(J::Obj(v));
                }
                loop {
                    self.ws();
                    if self.b.get(self.i) != Some(&b'"') {
                        return Err(self.err("kalit (satr) kutilgan"));
                    }
                    let k = self.string()?;
                    self.ws();
                    if self.b.get(self.i) != Some(&b':') {
                        return Err(self.err("':' kutilgan"));
                    }
                    self.i += 1;
                    let x = self.val(depth + 1)?;
                    v.push((k, x));
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(J::Obj(v));
                        }
                        _ => return Err(self.err("',' yoki '}' kutilgan")),
                    }
                }
            }
            Some(c) if *c == b'-' || c.is_ascii_digit() => {
                let s = self.i;
                if self.b[self.i] == b'-' {
                    self.i += 1;
                }
                let digits = |p: &mut Self| {
                    let s = p.i;
                    while p.i < p.b.len() && p.b[p.i].is_ascii_digit() {
                        p.i += 1;
                    }
                    p.i > s
                };
                if !digits(self) {
                    return Err(self.err("son notöğri"));
                }
                if self.b.get(self.i) == Some(&b'.') {
                    self.i += 1;
                    if !digits(self) {
                        return Err(self.err("son notöğri"));
                    }
                }
                if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
                    self.i += 1;
                    if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                        self.i += 1;
                    }
                    if !digits(self) {
                        return Err(self.err("son notöğri"));
                    }
                }
                Ok(J::Num(String::from_utf8_lossy(&self.b[s..self.i]).into_owned()))
            }
            _ => Err(self.err("kutilmagan belgi")),
        }
    }
    fn string(&mut self) -> Result<String, String> {
        self.i += 1; // "
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.i) else { return Err(self.err("satr yopilmagan")) };
            self.i += 1;
            match c {
                b'"' => return Ok(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let Some(&e) = self.b.get(self.i) else { return Err(self.err("satr yopilmagan")) };
                    self.i += 1;
                    let ch = match e {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'/' => '/',
                        b'\\' => '\\',
                        b'"' => '"',
                        b'u' => {
                            let hex = |p: &mut Self| -> Option<u32> {
                                let h = core::str::from_utf8(p.b.get(p.i..p.i + 4)?).ok()?;
                                let v = u32::from_str_radix(h, 16).ok()?;
                                p.i += 4;
                                Some(v)
                            };
                            let Some(mut v) = hex(self) else { return Err(self.err("\\u notöğri")) };
                            // surrogat juftlik
                            if (0xd800..0xdc00).contains(&v) && self.b.get(self.i..self.i + 2) == Some(b"\\u") {
                                self.i += 2;
                                if let Some(lo) = hex(self) {
                                    v = 0x10000 + ((v - 0xd800) << 10) + (lo.wrapping_sub(0xdc00) & 0x3ff);
                                }
                            }
                            char::from_u32(v).unwrap_or('\u{fffd}')
                        }
                        _ => return Err(self.err("notöğri escape")),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                c if c < 0x20 => return Err(self.err("satr içida boşqaruv belgisi")),
                c => out.push(c),
            }
        }
    }
}

/// JSON matnini tahlil qiladi (xato — qator/ustun bilan).
pub fn parse(text: &str) -> Result<J, String> {
    let t = text.trim_start_matches('\u{feff}');
    let mut p = P { b: t.as_bytes(), i: 0 };
    let v = p.val(0)?;
    p.ws();
    if p.i < p.b.len() {
        return Err(p.err("qiymatdan keyin ortiqça matn"));
    }
    Ok(v)
}

fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&alloc::format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
}

fn is_url(s: &str) -> bool {
    (s.starts_with("http://") || s.starts_with("https://")) && !s.contains(char::is_whitespace) && s.len() < 2000
}

fn render(v: &J, ind: usize, out: &mut String, budget: &mut usize) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let pad = |n: usize, o: &mut String| (0..n).for_each(|_| o.push_str("  "));
    match v {
        J::Null => out.push_str("<span class=\"jn\">null</span>"),
        J::Bool(b) => out.push_str(if *b { "<span class=\"jn\">true</span>" } else { "<span class=\"jn\">false</span>" }),
        J::Num(n) => {
            out.push_str("<span class=\"jd\">");
            out.push_str(n);
            out.push_str("</span>");
        }
        J::Str(s) => {
            if is_url(s) {
                out.push_str("<span class=\"js\">\"<a href=\"");
                out.push_str(&crate::html::esc_attr(s));
                out.push_str("\">");
                esc(s, out);
                out.push_str("</a>\"</span>");
            } else {
                out.push_str("<span class=\"js\">\"");
                esc(s, out);
                out.push_str("\"</span>");
            }
        }
        J::Arr(a) if a.is_empty() => out.push_str("[]"),
        J::Obj(o) if o.is_empty() => out.push_str("{}"),
        J::Arr(a) => {
            out.push_str("[\n");
            for (k, x) in a.iter().enumerate() {
                pad(ind + 1, out);
                render(x, ind + 1, out, budget);
                if k + 1 < a.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            pad(ind, out);
            out.push(']');
        }
        J::Obj(o) => {
            out.push_str("{\n");
            for (k, (key, x)) in o.iter().enumerate() {
                pad(ind + 1, out);
                out.push_str("<span class=\"jk\">\"");
                esc(key, out);
                out.push_str("\"</span>: ");
                render(x, ind + 1, out, budget);
                if k + 1 < o.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            pad(ind, out);
            out.push('}');
        }
    }
}

fn count(v: &J) -> usize {
    match v {
        J::Arr(a) => 1 + a.iter().map(count).sum::<usize>(),
        J::Obj(o) => 1 + o.iter().map(|(_, x)| count(x)).sum::<usize>(),
        _ => 1,
    }
}

/// Brauzer uçun JSON körinişi (HTML). Yaroqsiz JSON — xato xabari va xom matn.
pub fn view_html(text: &str, name: &str) -> String {
    let mut h = String::from(
        "<style>body{background:#fbfbfd;color:#24292f}pre{font-family:monospace;font-size:14px;line-height:1.45;white-space:pre-wrap}\
         .jk{color:#8250df}.js{color:#0a7d32}.jd{color:#0550ae}.jn{color:#cf222e;font-weight:bold}\
         .top{font-family:sans-serif;font-size:13px;color:#57606a;border-bottom:1px solid #d0d7de;padding-bottom:6px}\
         .err{background:#ffebe9;border:1px solid #ff818266;color:#82071e;padding:8px;border-radius:6px}</style>",
    );
    h.push_str("<title>");
    esc(name, &mut h);
    h.push_str("</title>");
    match parse(text) {
        Ok(v) => {
            let kind = match &v {
                J::Arr(a) => alloc::format!("massiv, {} element", a.len()),
                J::Obj(o) => alloc::format!("obyekt, {} kalit", o.len()),
                _ => String::from("oddiy qiymat"),
            };
            h.push_str(&alloc::format!("<div class=top>JSON · {} · {} KB · {} tugun</div><pre>", kind, text.len().div_ceil(1024), count(&v)));
            let mut budget = 200_000;
            render(&v, 0, &mut h, &mut budget);
            if budget == 0 {
                h.push_str("\n… (qisqartirildi)");
            }
            h.push_str("</pre>");
        }
        Err(e) => {
            h.push_str("<div class=err><b>Yaroqsiz JSON:</b> ");
            esc(&e, &mut h);
            h.push_str("</div><pre>");
            esc(&text[..text.len().min(512 * 1024)], &mut h);
            h.push_str("</pre>");
        }
    }
    h
}

/// O'z-özini tekşiruv.
pub fn self_test() -> Result<usize, &'static str> {
    let ok = r#"{"a": [1, -2.5e3, true, null], "b": {"c": "x\"yé😀"}, "u": "https://zamin.app"}"#;
    let v = parse(ok).map_err(|_| "yaroqli JSON rad etildi")?;
    let J::Obj(o) = &v else { return Err("obyekt kutilgan") };
    if o.len() != 3 || count(&v) != 9 {
        return Err("tugunlar soni");
    }
    match &o[1].1 {
        J::Obj(c) => match &c[0].1 {
            J::Str(s) if s == "x\"yé😀" => {}
            _ => return Err("escape / surrogat"),
        },
        _ => return Err("ichki obyekt"),
    }
    for bad in ["{\"a\":1,}", "[1 2]", "{a:1}", "\"abc", "01x", "[1]]", "{\"a\" 1}", "tru"] {
        if parse(bad).is_ok() {
            return Err("yaroqsiz JSON qabul qilindi");
        }
    }
    let e = parse("{\n  \"a\": ,\n}").err().unwrap_or_default();
    if !e.contains("2-qator") {
        return Err("xato joyi");
    }
    let h = view_html(ok, "a.json");
    if !h.contains("class=\"jk\"") || !h.contains("<a href=\"https://zamin.app\">") || !h.contains("obyekt, 3 kalit") {
        return Err("körinis");
    }
    if !view_html("{oops", "b.json").contains("Yaroqsiz JSON") {
        return Err("xato körinişi");
    }
    // çuqurlik himoyasi
    let deep: String = "[".repeat(500);
    if parse(&deep).is_ok() {
        return Err("çuqurlik");
    }
    Ok(13)
}
