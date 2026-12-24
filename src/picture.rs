//! Pictures through GDI+: PNG in and out, thumbnails, and the panel's rounded boxes.
use std::{ffi::c_void, mem::zeroed, ptr::{null, null_mut}};
use windows_sys::{core::GUID, Win32::{
    Foundation::{GlobalFree, RECT},
    Graphics::{Gdi::{BITMAPINFOHEADER, HBITMAP, HDC}, GdiPlus::*},
    System::{Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream}, Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE}},
}};

const PNG: GUID = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
const RGB24: i32 = 0x0002_1808;
const PARGB32: i32 = 0x000E_200B;

pub fn start() {
    unsafe {
        let (mut token, mut input): (usize, GdiplusStartupInput) = (0, zeroed());
        input.GdiplusVersion = 1;
        GdiplusStartup(&mut token, &input, null_mut());
    }
}

/// A GDI+ bitmap that is freed with its owner. Used by one thread at a time.
pub struct Image(*mut GpBitmap);
unsafe impl Send for Image {}
impl Drop for Image { fn drop(&mut self) { unsafe { GdipDisposeImage(self.0 as _) }; } }
impl Image {
    pub fn size(&self) -> (i32, i32) {
        let (mut w, mut h) = (0, 0);
        unsafe { GdipGetImageWidth(self.0 as _, &mut w); GdipGetImageHeight(self.0 as _, &mut h); }
        (w as i32, h as i32)
    }
}
pub type Thumb = Image;

/// Copies the pixels, so the clipboard can be closed right after.
pub unsafe fn from_hbitmap(b: HBITMAP) -> Option<Image> {
    let mut p = null_mut();
    (GdipCreateBitmapFromHBITMAP(b, null_mut(), &mut p) == Ok && !p.is_null()).then(|| Image(p))
}

/// The few IStream methods needed here; windows-sys has no COM interfaces.
#[repr(C)]
struct StreamVtbl {
    query: usize, add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    read: usize, write: usize,
    seek: unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> i32,
}
struct Stream(*mut c_void);
impl Stream {
    fn new(data: &[u8]) -> Option<Stream> {
        unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
            if mem.is_null() { return None; }
            std::ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(mem) as *mut u8, data.len());
            GlobalUnlock(mem);
            let mut s = null_mut();
            if CreateStreamOnHGlobal(mem, 1, &mut s) != 0 { GlobalFree(mem); return None; }
            Some(Stream(s))
        }
    }
    fn vtbl(&self) -> &StreamVtbl { unsafe { &**(self.0 as *mut *mut StreamVtbl) } }
}
impl Drop for Stream { fn drop(&mut self) { unsafe { (self.vtbl().release)(self.0) }; } }

pub fn to_png(i: &Image) -> Option<Vec<u8>> {
    unsafe {
        let s = Stream::new(&[])?;
        if GdipSaveImageToStream(i.0 as _, s.0 as _, &PNG, null()) != Ok { return None; }
        let (mut n, mut mem) = (0u64, null_mut());
        if (s.vtbl().seek)(s.0, 0, 1, &mut n) != 0 || GetHGlobalFromStream(s.0 as _, &mut mem) != 0 || n == 0 { return None; }
        let v = std::slice::from_raw_parts(GlobalLock(mem) as *const u8, n as usize).to_vec();
        GlobalUnlock(mem);
        Some(v)
    }
}

fn canvas(w: i32, h: i32, format: i32, paint: impl FnOnce(*mut GpGraphics)) -> Option<Image> {
    unsafe {
        let (mut p, mut g) = (null_mut(), null_mut());
        if GdipCreateBitmapFromScan0(w, h, 0, format, null(), &mut p) != Ok || p.is_null() { return None; }
        let i = Image(p);
        if GdipGetImageGraphicsContext(p as _, &mut g) != Ok { return None; }
        paint(g);
        GdipDeleteGraphics(g);
        Some(i)
    }
}

fn from_png<T>(b: &[u8], f: impl FnOnce(&Image) -> Option<T>) -> Option<T> {
    unsafe {
        let s = Stream::new(b)?; // has to outlive the picture that reads from it
        let mut p = null_mut();
        if GdipCreateBitmapFromStream(s.0 as _, &mut p) != Ok || p.is_null() { return None; }
        f(&Image(p))
    }
}

/// At most 640 x 200, never enlarged.
pub fn thumb(png: &[u8]) -> Option<Image> {
    from_png(png, |full| {
        let (w, h) = full.size();
        let k = (640.0 / w as f64).min(200.0 / h as f64).min(1.0);
        let (tw, th) = (((w as f64 * k) as i32).max(1), ((h as f64 * k) as i32).max(1));
        canvas(tw, th, PARGB32, |g| unsafe {
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipDrawImageRectI(g, full.0 as _, 0, 0, tw, th);
        })
    })
}

/// The picture as CF_DIB bytes: a header and 24-bit rows, bottom row first.
pub fn to_dib(png: &[u8]) -> Option<Vec<u8>> {
    from_png(png, |full| unsafe {
        let (w, h) = full.size();
        let flat = canvas(w, h, RGB24, |g| { GdipGraphicsClear(g, 0xFFFF_FFFF); GdipDrawImageRectI(g, full.0 as _, 0, 0, w, h); })?;
        let mut d: BitmapData = zeroed();
        if GdipBitmapLockBits(flat.0, &Rect { X: 0, Y: 0, Width: w, Height: h }, ImageLockModeRead as u32, RGB24, &mut d) != Ok { return None; }
        let row = (w as usize * 3 + 3) & !3;
        let head = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: h, biPlanes: 1, biBitCount: 24, biSizeImage: (row * h as usize) as u32, ..zeroed() };
        let mut v = std::slice::from_raw_parts(&head as *const _ as *const u8, 40).to_vec();
        v.resize(40 + row * h as usize, 0);
        for y in 0..h as usize {
            let src = (d.Scan0 as *const u8).offset(d.Stride as isize * (h as usize - 1 - y) as isize);
            std::ptr::copy_nonoverlapping(src, v.as_mut_ptr().add(40 + y * row), w as usize * 3);
        }
        GdipBitmapUnlockBits(flat.0, &mut d);
        Some(v)
    })
}

fn argb(c: u32) -> u32 { 0xFF00_0000 | (c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF } // from a COLORREF

unsafe fn on(dc: HDC, clip: Option<RECT>, f: impl FnOnce(*mut GpGraphics)) {
    let mut g = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != Ok { return; }
    if let Some(c) = clip { GdipSetClipRectI(g, c.left, c.top, c.right - c.left, c.bottom - c.top, CombineModeReplace); }
    f(g);
    GdipDeleteGraphics(g); // drawn before any GDI text that follows
}

pub unsafe fn rounded(dc: HDC, clip: Option<RECT>, r: RECT, d: i32, fill: u32, edge: u32) {
    on(dc, clip, |g| {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let (mut p, mut b, mut e) = (null_mut(), null_mut(), null_mut());
        GdipCreatePath(FillModeAlternate, &mut p);
        let (x, y, x2, y2) = (r.left, r.top, r.right - d - 1, r.bottom - d - 1);
        for (x, y, a) in [(x, y, 180.0), (x2, y, 270.0), (x2, y2, 0.0), (x, y2, 90.0)] { GdipAddPathArcI(p, x, y, d, d, a, 90.0); }
        GdipClosePathFigure(p);
        GdipCreateSolidFill(argb(fill), &mut b);
        GdipCreatePen1(argb(edge), 1.0, UnitPixel, &mut e);
        GdipFillPath(g, b as _, p);
        GdipDrawPath(g, e, p);
        GdipDeletePen(e);
        GdipDeleteBrush(b as _);
        GdipDeletePath(p);
    });
}

pub unsafe fn draw(dc: HDC, clip: RECT, i: &Image, x: i32, y: i32, w: i32, h: i32) {
    on(dc, Some(clip), |g| {
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        GdipDrawImageRectI(g, i.0 as _, x, y, w, h);
    });
}

/// A made-up picture for the self-test.
pub fn sample() -> Vec<u8> {
    to_png(&canvas(320, 90, RGB24, |g| unsafe { GdipGraphicsClear(g, 0xFF46_82B4); }).unwrap()).unwrap()
}
