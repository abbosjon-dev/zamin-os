#!/bin/bash
# JS parser tekşiruvi xostda: js.rs dan leksik tahlilçi + AST + parser ajratilib,
# kompilyatsiya qilinadi va berilgan .js fayllar tahlil qilinadi.
# Foydalaniş: scripts/agent/jsparse.sh fayl1.js fayl2.js ...
H=${JSH_DIR:-/tmp/zamin-jsh}; mkdir -p $H
S=$(cd "$(dirname "$0")/../.." && pwd)/src/js.rs; R=$(dirname "$S")
A=$(grep -n "^// ---------------- AST" $S | cut -d: -f1)
P=$(grep -n "^// ---------------- Tahlilçi" $S | cut -d: -f1)
Q=$(grep -n "^// ---------------- Qiymatlar" $S | cut -d: -f1)
K=$(grep -n "^const K_WREF" $S | cut -d: -f1)
{ echo '#![allow(warnings)]
extern crate alloc;
mod html { pub struct Doc; pub fn decode_entities(s:&str)->alloc::string::String{s.into()} }
#[path="BIGINT"] mod bigint;
#[path="REGEX"] mod regex;
mod jsx { pub fn transform(s:&str)->Option<alloc::string::String>{None} }
mod js {'
sed -n "1,${K}p" $S | grep -v "^//!"
sed -n "${P},$((Q-1))p" $S
echo 'pub fn stack_left() -> usize { 1<<20 }
fn num_str(n: f64) -> String { format!("{}", n) }'
awk '/^fn static_key/,/^}/' $S
echo '#[derive(Clone)] pub struct Value;
pub fn parse_file(src:&str)->Result<usize,String>{ let t=lex(src)?; let mut p=Parser{t,i:0}; match p.program(){Ok(v)=>Ok(v.len()),Err(e)=>{let lo=p.i.saturating_sub(12); let ctx:Vec<String>=p.t[lo..(p.i+6).min(p.t.len())].iter().enumerate().map(|(k,t)| { let s=match t{Tok::Id(s)=>s.clone(),Tok::P(s)=>s.to_string(),Tok::Num(n)=>format!("{}",n),Tok::Str(s)=>format!("{:?}",s),o=>format!("{:?}",o)}; if lo+k+1==p.i {format!("<<{}>>",s)} else {s} }).collect(); Err(format!("{} | {}",e,ctx.join(" ")))}}}
}
fn main(){ for f in std::env::args().skip(1){ let s=std::fs::read_to_string(&f).unwrap(); let r=std::thread::Builder::new().stack_size(256<<20).spawn(move||js::parse_file(&s)).unwrap().join().unwrap(); println!("{}: {:?}", f.rsplit("/").next().unwrap(), r.map_err(|e| e.chars().take(300).collect::<String>())); } }'
} | sed -e "s|BIGINT|$R/bigint.rs|" -e "s|REGEX|$R/regex.rs|" > $H/main.rs
(cd $H && rustc --edition 2021 -O -A warnings main.rs -o jsh 2>&1 | grep -E "^error" -A6 | head -30)
[ $# -gt 0 ] && $H/jsh "$@"
