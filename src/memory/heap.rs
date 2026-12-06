//! Kernel heap: böş bloklar röyxati (free list) allokatori.
//! Bloklar manzil böyiça tartiblangan, böşatilganda qöşnilar bilan birlaştiriladi.
//! Bu `alloc` crateʼini (Box, Vec, String...) işlatiş imkonini beradi —
//! `alloc` Rustʼning öz standart qismi, taşqi kutubxona emas.

use super::{PAGE_SIZE, align_up, frame};
use crate::sync::SpinLock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{self, null_mut};

const MIN_BLOCK: usize = 16; // = size_of::<Node>()
const HEAP_PAGES: usize = 8192; // 32 MiB (boşlanğiç)
const GROW_PAGES: usize = 4096; // kengaytiriş qadami: 16 MiB
const HEAP_MAX: usize = 640 * 1024 * 1024; // uyumning eng katta hajmi (fizik xotira yetganiça)

struct Node {
    size: usize,
    next: *mut Node,
}

/// Kiçik bloklar (≤ SMALL_MAX, tekislaş ≤ 16): ölçam sinflari böyiça LIFO röyxatlar —
/// ajratiş / böşatiş O(1). Katta bloklar — manzil tartibidagi böş bloklar röyxati.
const SMALL_MAX: usize = 4096;
const BINS: usize = SMALL_MAX / MIN_BLOCK;
/// O'rta bloklar (SMALL_MAX..=MID_MAX): 2 ning darajasiga yaxlitlanib, sinf röyxatlarida.
const MID_MAX: usize = 256 * 1024;
const MID_BINS: usize = 6; // 8K, 16K, 32K, 64K, 128K, 256K
const CHUNK: usize = 64 * 1024; // kiçik bloklar kesib olinadigan bölak

struct FreeList {
    head: *mut Node,
    total: usize,
    used: usize,
    bins: [*mut Node; BINS],
    mid: [*mut Node; MID_BINS],
    bump: usize,
    bump_end: usize,
}

unsafe impl Send for FreeList {}

pub struct KernelHeap(SpinLock<FreeList>);

#[global_allocator]
static HEAP: KernelHeap =
    KernelHeap(SpinLock::new(FreeList { head: null_mut(), total: 0, used: 0, bins: [null_mut(); BINS], mid: [null_mut(); MID_BINS], bump: 0, bump_end: 0 }));

fn is_small(layout: &Layout) -> bool {
    layout.align() <= MIN_BLOCK && block_size(layout) <= SMALL_MAX
}

fn block_size(layout: &Layout) -> usize {
    let s = align_up(layout.size().max(MIN_BLOCK), MIN_BLOCK);
    if s > SMALL_MAX && s <= MID_MAX && layout.align() <= PAGE_SIZE { s.next_power_of_two() } else { s }
}

/// O'rta blok sinfi (None — o'rta emas).
fn mid_bin(layout: &Layout) -> Option<usize> {
    let s = block_size(layout);
    (s > SMALL_MAX && s <= MID_MAX && layout.align() <= PAGE_SIZE).then(|| s.trailing_zeros() as usize - 13)
}

impl FreeList {
    /// [addr, addr+size) ni röyxatga qöşadi va qöşnilar bilan birlaştiradi.
    unsafe fn insert(&mut self, addr: usize, size: usize) {
        unsafe {
            let mut prev: *mut Node = null_mut();
            let mut cur = self.head;
            while !cur.is_null() && (cur as usize) < addr {
                prev = cur;
                cur = (*cur).next;
            }

            let node = addr as *mut Node;
            node.write(Node { size, next: cur });

            // Keyingisi bilan birlaştiriş
            if !cur.is_null() && addr + size == cur as usize {
                (*node).size += (*cur).size;
                (*node).next = (*cur).next;
            }
            // Oldingisi bilan birlaştiriş
            if !prev.is_null() && prev as usize + (*prev).size == addr {
                (*prev).size += (*node).size;
                (*prev).next = (*node).next;
            } else if prev.is_null() {
                self.head = node;
            } else {
                (*prev).next = node;
            }
        }
    }

    unsafe fn alloc(&mut self, layout: Layout) -> *mut u8 {
        let size = block_size(&layout);
        if is_small(&layout) {
            unsafe { return self.alloc_small(size) };
        }
        if let Some(b) = mid_bin(&layout) {
            let n = self.mid[b];
            if !n.is_null() && (n as usize) % layout.align() == 0 {
                unsafe { self.mid[b] = (*n).next };
                self.used += size;
                return n as *mut u8;
            }
        }
        unsafe { self.alloc_big(size, layout.align().max(MIN_BLOCK)) }
    }

    unsafe fn alloc_small(&mut self, size: usize) -> *mut u8 {
        let bi = size / MIN_BLOCK - 1;
        unsafe {
            let n = self.bins[bi];
            if !n.is_null() {
                self.bins[bi] = (*n).next;
                self.used += size;
                return n as *mut u8;
            }
            if self.bump + size > self.bump_end {
                // Eski bölak qoldig'i tegişli sinfga
                let rest = self.bump_end - self.bump;
                if rest >= MIN_BLOCK {
                    self.free_small(self.bump, rest);
                }
                let c = self.alloc_big(CHUNK, MIN_BLOCK);
                if c.is_null() {
                    self.bump = 0;
                    self.bump_end = 0;
                    return self.alloc_big(size, MIN_BLOCK);
                }
                self.used -= CHUNK; // bölakning özi "işlatilgan" hisoblanmaydi
                self.bump = c as usize;
                self.bump_end = c as usize + CHUNK;
            }
            let p = self.bump;
            self.bump += size;
            self.used += size;
            p as *mut u8
        }
    }

    unsafe fn free_small(&mut self, addr: usize, size: usize) {
        let bi = size / MIN_BLOCK - 1;
        let n = addr as *mut Node;
        unsafe {
            (*n).size = size;
            (*n).next = self.bins[bi];
        }
        self.bins[bi] = n;
    }

    unsafe fn alloc_big(&mut self, size: usize, align: usize) -> *mut u8 {
        unsafe {
            let mut prev: *mut Node = null_mut();
            let mut cur = self.head;
            while !cur.is_null() {
                let start = cur as usize;
                let end = start + (*cur).size;
                let aligned = align_up(start, align);
                if aligned + size <= end {
                    let next = (*cur).next;
                    // Blokni röyxatdan olib taşlaymiz
                    if prev.is_null() {
                        self.head = next;
                    } else {
                        (*prev).next = next;
                    }
                    // Old va orqa qoldiqlarni qaytaramiz (ular 16 ga karrali)
                    if aligned > start {
                        self.insert(start, aligned - start);
                    }
                    if aligned + size < end {
                        self.insert(aligned + size, end - aligned - size);
                    }
                    self.used += size;
                    return aligned as *mut u8;
                }
                prev = cur;
                cur = (*cur).next;
            }
        }
        null_mut()
    }
}

unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut h = self.0.lock();
        let p = unsafe { h.alloc(layout) };
        if !p.is_null() {
            return p;
        }
        // Joy tugadi: fizik xotiradan yangi bölak olib uyumni kengaytiramiz
        // (brauzerdagi katta sahifalar, rasmlar). Jami HEAP_MAX gaça.
        let need = align_up(block_size(&layout).max(CHUNK) + layout.align() + MIN_BLOCK, PAGE_SIZE) / PAGE_SIZE;
        let mut pages = need.max(GROW_PAGES);
        while pages >= need && h.total + pages * PAGE_SIZE <= HEAP_MAX {
            if let Some(base) = frame::alloc_contiguous(pages) {
                h.total += pages * PAGE_SIZE;
                unsafe {
                    ptr::write_bytes(base as *mut u8, 0, MIN_BLOCK);
                    h.insert(base, pages * PAGE_SIZE);
                    return h.alloc(layout);
                }
            }
            pages /= 2;
        }
        null_mut()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let size = block_size(&layout);
        let mut h = self.0.lock();
        h.used -= size;
        if is_small(&layout) {
            unsafe { h.free_small(ptr as usize, size) };
            return;
        }
        if let Some(b) = mid_bin(&layout) {
            let n = ptr as *mut Node;
            unsafe {
                (*n).size = size;
                (*n).next = h.mid[b];
            }
            h.mid[b] = n;
            return;
        }
        unsafe { h.insert(ptr as usize, size) };
    }
}

pub fn init() {
    let base = frame::alloc_contiguous(HEAP_PAGES).expect("heap uçun xotira yetmadi");
    let size = HEAP_PAGES * PAGE_SIZE;
    let mut h = HEAP.0.lock();
    h.total = size;
    unsafe {
        ptr::write_bytes(base as *mut u8, 0, MIN_BLOCK);
        h.insert(base, size);
    }
}

/// (işlatilgan, jami) baytlarda
pub fn stats() -> (usize, usize) {
    let h = HEAP.0.lock();
    (h.used, h.total)
}
