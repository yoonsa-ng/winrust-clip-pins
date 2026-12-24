//! The Win+V panel: its window, keys, mouse, drawing, and reading from and pasting to the clipboard.
//! The state sits in one RefCell. Win32 calls that send messages back here run outside `app(..)`.
use crate::{log, picture::{self, Image}, store::{units, Clip, Content, Store}, wide};
use std::{cell::RefCell, mem::{size_of, zeroed}, ptr::{null, null_mut}, sync::Mutex, thread, time::Duration};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Registry::*},
    UI::{Controls::{EM_SETSEL, WM_MOUSELEAVE}, HiDpi::GetDpiForMonitor, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub const TITLE: &str = "WinRust ClipPins"; // the same name and messages as the C# version, so either can stop the other
pub const SHOW: u32 = 0x8001;
pub const QUIT: u32 = 0x8002;
const PICTURE_READY: u32 = 0x8010;
const READ: usize = 1; // timers
const KEY: usize = 2;
const CF_TEXT16: u32 = 13;
const CF_DIB24: u32 = 8;
const CF_BITMAP: u32 = 2;

struct Palette { back: u32, card: u32, hover: u32, text: u32, dim: u32, accent: u32, edge: u32, dark: bool }

impl Palette {
    /// WinRust's own light or dark style, else Windows' setting.
    fn current() -> Palette {
        let c = |r: u32, g: u32, b: u32| r | g << 8 | b << 16;
        let f = std::path::PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(r"WinRust\style.txt");
        let s = std::fs::read_to_string(f).unwrap_or_default().to_lowercase();
        let dark = s.contains("dark") || !s.contains("light") && unsafe {
            let (mut v, mut n) = (1u32, 4u32);
            RegGetValueW(HKEY_CURRENT_USER, wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(), wide("AppsUseLightTheme").as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut v as *mut u32 as _, &mut n) == 0 && v == 0
        };
        if dark { Palette { dark, back: c(32, 32, 32), card: c(45, 45, 45), hover: c(60, 60, 60), text: c(255, 255, 255), dim: c(170, 170, 170), accent: c(96, 205, 255), edge: c(70, 70, 70) } }
        else { Palette { dark, back: c(243, 243, 243), card: c(255, 255, 255), hover: c(232, 240, 248), text: c(27, 27, 27), dim: c(100, 100, 100), accent: c(0, 95, 184), edge: c(222, 222, 222) } }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Spot { None, Card(usize), Pin(usize), Remove(usize), Tab(bool), Clear }

pub struct App {
    pub store: Store,
    view: Vec<usize>, // places in store.items
    search: Vec<u16>,
    recent: bool, // the Recent tab is open, else Pinned
    pal: Palette,
    k: f32,
    fonts: [HFONT; 3], // text, small, icons
    edit: HWND,
    scroll: i32,
    sel: usize,
    hover: Spot,
    press: Spot,
    target: HWND, // the window to paste into
    own_seq: u32, // the clipboard state our own paste made
    tries: u32,
    hotkey: bool,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });
static PICTURES: Mutex<Vec<Clip>> = Mutex::new(Vec::new()); // packed on a thread of their own

pub fn app<R>(f: impl FnOnce(&mut App) -> R) -> R { APP.with_borrow_mut(|a| f(a.as_mut().expect("no panel yet"))) }

pub fn install(store: Store) {
    let a = App { store, view: vec![], search: vec![], recent: false, pal: Palette::current(), k: 1.0, fonts: [null_mut(); 3], edit: null_mut(), scroll: 0, sel: 0,
        hover: Spot::None, press: Spot::None, target: null_mut(), own_seq: 0, tries: 0, hotkey: false };
    APP.set(Some(a));
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT { RECT { left: x, top: y, right: x + w, bottom: y + h } }
fn inside(r: RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }

impl App {
    fn s(&self, v: i32) -> i32 { (v as f32 * self.k).round() as i32 }
    pub fn size(&self) -> (i32, i32) { (self.s(380), self.s(540)) }
    fn list(&self) -> RECT { let (w, h) = self.size(); RECT { left: 0, top: self.s(92), right: w, bottom: h - self.s(40) } }
    fn height(&self, i: usize) -> i32 { self.s(if self.store.items[self.view[i]].is_text() { 60 } else { 108 }) }
    fn tab(&self, recent: bool) -> RECT { rect(self.s(if recent { 192 } else { 12 }), self.s(56), self.s(176), self.s(30)) }
    fn clear(&self) -> RECT { let (w, h) = self.size(); rect(w - self.s(112), h - self.s(34), self.s(100), self.s(26)) }
    fn button(&self, card: RECT, n: i32) -> RECT { rect(card.right - self.s(32), card.top + self.s(4) + n * self.s(27), self.s(28), self.s(25)) }

    /// The cards that are in view, with their places.
    fn cards(&self) -> Vec<(usize, RECT)> {
        let (l, mut y, mut v) = (self.list(), self.list().top - self.scroll, vec![]);
        for i in 0..self.view.len() {
            if y > l.bottom { break; }
            let h = self.height(i);
            if y + h >= l.top { v.push((i, rect(self.s(12), y, l.right - self.s(24), h))); }
            y += h + self.s(6);
        }
        v
    }

    fn clamp(&mut self) {
        let total: i32 = (0..self.view.len()).map(|i| self.height(i) + self.s(6)).sum();
        let l = self.list();
        self.scroll = self.scroll.min(total - (l.bottom - l.top)).max(0);
    }

    pub fn refresh(&mut self) {
        self.view = self.store.view(&self.search, self.recent);
        self.sel = self.sel.min(self.view.len().saturating_sub(1));
        self.hover = Spot::None;
        self.clamp();
    }

    pub fn switch(&mut self, recent: bool) { (self.recent, self.sel, self.scroll) = (recent, 0, 0); self.refresh(); }

    fn step(&mut self, d: i32) {
        if self.view.is_empty() { return; }
        self.sel = (self.sel as i32 + d).clamp(0, self.view.len() as i32 - 1) as usize;
        let l = self.list();
        let top = l.top - self.scroll + (0..self.sel).map(|i| self.height(i) + self.s(6)).sum::<i32>();
        let bottom = top + self.height(self.sel);
        if top < l.top { self.scroll -= l.top - top; }
        if bottom > l.bottom { self.scroll += bottom - l.bottom; }
        self.clamp();
    }

    fn spot(&self, x: i32, y: i32) -> Spot {
        if inside(self.clear(), x, y) { return Spot::Clear; }
        for r in [false, true] { if inside(self.tab(r), x, y) { return Spot::Tab(r); } }
        if !inside(self.list(), x, y) { return Spot::None; }
        self.cards().into_iter().find(|c| inside(c.1, x, y)).map_or(Spot::None, |(i, r)| {
            if inside(self.button(r, 0), x, y) { Spot::Pin(i) } else if inside(self.button(r, 1), x, y) { Spot::Remove(i) } else { Spot::Card(i) }
        })
    }

    pub fn scale(&mut self, k: f32) {
        self.k = k;
        for (i, (name, px)) in [("Segoe UI", 14.0), ("Segoe UI", 12.0), ("Segoe MDL2 Assets", 14.0)].into_iter().enumerate() {
            unsafe {
                if !self.fonts[i].is_null() { DeleteObject(self.fonts[i]); }
                self.fonts[i] = CreateFontW(-(px * k).round() as i32, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0, CLEARTYPE_QUALITY as _, 0, wide(name).as_ptr());
            }
        }
        self.pal = Palette::current();
    }

    unsafe fn text(&self, dc: HDC, t: &[u16], font: usize, mut r: RECT, color: u32, how: u32) {
        SelectObject(dc, self.fonts[font]);
        SetTextColor(dc, color);
        DrawTextW(dc, t.as_ptr(), t.len() as i32, &mut r, how | DT_NOPREFIX);
    }

    pub unsafe fn paint(&self, dc: HDC) {
        let (p, (w, h), l) = (&self.pal, self.size(), self.list());
        let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let (saved, mid) = (SaveDC(dc), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let fill = |r: &RECT, c: u32| { SetDCBrushColor(dc, c); FillRect(dc, r, GetStockObject(DC_BRUSH)); };
        SetBkMode(dc, TRANSPARENT as i32);
        fill(&rect(0, 0, w, h), p.back);
        picture::rounded(dc, None, rect(self.s(12), self.s(12), w - self.s(24), self.s(38)), self.s(12), p.card, p.edge);
        let pins = self.store.pins();
        for r in [false, true] {
            let (t, open) = (self.tab(r), self.recent == r && self.search.is_empty());
            let label = if r { format!("Recent  {}", self.store.items.len() - pins) } else { format!("Pinned  {pins}") };
            self.text(dc, &u(&label), 0, t, if open { p.accent } else { p.dim }, mid);
            if open { fill(&rect((t.left + t.right) / 2 - self.s(20), t.bottom - self.s(3), self.s(40), self.s(3)), p.accent); }
        }
        IntersectClipRect(dc, l.left, l.top, l.right, l.bottom);
        for (i, r) in self.cards() {
            let c = &self.store.items[self.view[i]];
            let on = matches!(self.hover, Spot::Card(x) | Spot::Pin(x) | Spot::Remove(x) if x == i);
            picture::rounded(dc, Some(l), r, self.s(12), if on { p.hover } else { p.card }, if i == self.sel { p.accent } else { p.edge });
            let body = rect(r.left + self.s(12), r.top + self.s(9), r.right - r.left - self.s(50), r.bottom - r.top - self.s(18));
            match (&c.content, &c.thumb) {
                (Content::Text(t), _) => {
                    let start = t.iter().position(|&c| c > 32).unwrap_or(0);
                    let t = &t[start..t.len().min(start + 400)];
                    self.text(dc, t, 0, body, p.text, DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS);
                }
                (_, Some(t)) => {
                    let ((tw, th), bw, bh) = (t.size(), body.right - body.left, body.bottom - body.top);
                    let z = (bw as f64 / tw as f64).min(bh as f64 / th as f64);
                    picture::draw(dc, l, t, body.left, body.top, (tw as f64 * z) as i32, (th as f64 * z) as i32);
                }
                _ => {}
            }
            self.text(dc, &u(if c.pinned { "\u{E77A}" } else { "\u{E718}" }), 2, self.button(r, 0), if c.pinned || self.hover == Spot::Pin(i) { p.accent } else { p.dim }, mid);
            if on || i == self.sel { self.text(dc, &u("\u{E74D}"), 2, self.button(r, 1), if self.hover == Spot::Remove(i) { p.accent } else { p.dim }, mid); }
        }
        if self.view.is_empty() {
            let t = if !self.search.is_empty() { "Nothing found" } else if self.recent { "Copy something and it shows up here" } else { "Nothing pinned yet" };
            self.text(dc, &u(t), 0, l, p.dim, mid);
        }
        SelectClipRgn(dc, null_mut());
        self.text(dc, &u("Enter paste   Ctrl+P pin   Tab switch"), 1, rect(self.s(18), h - self.s(34), self.s(240), self.s(26)), p.dim, DT_VCENTER | DT_SINGLELINE);
        self.text(dc, &u("Clear recent"), 1, self.clear(), p.accent, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        RestoreDC(dc, saved);
    }

    /// The whole panel as a bitmap; the caller deletes it.
    pub unsafe fn picture(&self, like: HDC) -> HBITMAP {
        let (w, h) = self.size();
        let (dc, bmp) = (CreateCompatibleDC(like), CreateCompatibleBitmap(like, w, h));
        let old = SelectObject(dc, bmp);
        self.paint(dc);
        SelectObject(dc, old);
        DeleteDC(dc);
        bmp
    }
}

// ---------- window ----------

pub unsafe fn create() -> HWND {
    let (me, class) = (GetModuleHandleW(null()), wide("WinRustClipPins"));
    let wc = WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: me, lpszClassName: class.as_ptr(), ..zeroed() };
    RegisterClassW(&wc);
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, class.as_ptr(), wide(TITLE).as_ptr(), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 380, 540, null_mut(), null_mut(), me, null());
    if h.is_null() { return h; }
    let edit = CreateWindowExW(0, wide("EDIT").as_ptr(), null(), WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32, 0, 0, 10, 10, h, null_mut(), me, null());
    app(|a| a.edit = edit);
    AddClipboardFormatListener(h);
    try_hotkey(h);
    h
}

pub fn has_hotkey() -> bool { app(|a| a.hotkey) }

/// Held by another program: asks again every 2 s.
unsafe fn try_hotkey(h: HWND) {
    let ok = has_hotkey() || RegisterHotKey(h, 1, MOD_WIN | MOD_NOREPEAT, b'V' as u32) != 0;
    app(|a| a.hotkey = ok);
    if ok { KillTimer(h, KEY); } else { SetTimer(h, KEY, 2000, None); }
}

unsafe fn redraw(h: HWND) { InvalidateRect(h, null(), 0); }
unsafe fn hide(h: HWND) { ShowWindow(h, SW_HIDE); }

unsafe fn open(h: HWND) {
    let (target, mut p, mut dx, mut dy) = (GetForegroundWindow(), POINT { x: 0, y: 0 }, 96u32, 96u32);
    GetCursorPos(&mut p);
    let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
    GetDpiForMonitor(mon, 0, &mut dx, &mut dy);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..zeroed() };
    GetMonitorInfoW(mon, &mut mi);
    let edit = app(|a| {
        a.scale(dx as f32 / 96.0);
        (a.target, a.search, a.sel, a.scroll) = (target, vec![], 0, 0);
        a.refresh();
        a.edit
    });
    let (font, at, (w, ht), gap, dark) = app(|a| (a.fonts[0], rect(a.s(28), a.s(22), a.s(324), a.s(22)), a.size(), a.s(8), a.pal.dark as i32));
    SetWindowTextW(edit, wide("").as_ptr());
    SendMessageW(edit, WM_SETFONT, font as usize, 0);
    SetWindowPos(edit, null_mut(), at.left, at.top, at.right - at.left, at.bottom - at.top, SWP_NOZORDER | SWP_NOACTIVATE);
    for (what, v) in [(33, 2), (20, dark)] { DwmSetWindowAttribute(h, what, &v as *const i32 as _, 4); } // round corners, dark frame
    let a = mi.rcWork;
    SetWindowPos(h, HWND_TOPMOST, p.x.min(a.right - w - gap).max(a.left), p.y.min(a.bottom - ht - gap).max(a.top), w, ht, SWP_SHOWWINDOW);
    SetForegroundWindow(h);
    SetFocus(edit);
    redraw(h);
}

/// A click or key on card `i`: paste it, pin or unpin it, or remove it.
unsafe fn act(h: HWND, what: Spot) {
    match what {
        Spot::None => return,
        Spot::Tab(r) => app(|a| a.switch(r)),
        Spot::Clear => app(|a| { a.store.clear_recent(); a.refresh(); }),
        Spot::Card(i) => {
            if let Some(c) = app(|a| a.view.get(i).map(|&n| a.store.items[n].content.clone())) { paste(h, &c); }
            return;
        }
        Spot::Pin(i) | Spot::Remove(i) => {
            let failed = app(|a| {
                let n = *a.view.get(i)?;
                let was = a.store.items[n].pinned;
                let pin = matches!(what, Spot::Pin(_));
                if pin { a.store.items[n].pinned = !was; } else { a.store.items.remove(n); }
                let e = if pin || was { a.store.save().err() } else { None };
                a.refresh();
                e
            });
            if let Some(e) = failed {
                log(&format!("pins not saved: {e}"));
                MessageBoxW(h, wide(&format!("Your pins could not be saved: {e}")).as_ptr(), wide("WinRust clipboard").as_ptr(), MB_ICONWARNING | MB_TOPMOST);
            }
        }
    }
    redraw(h);
}

/// Keys the panel takes before the search box sees them. True = handled.
pub unsafe fn key(h: HWND, m: &MSG) -> bool {
    if IsWindowVisible(h) == 0 { return false; }
    if m.message == WM_MOUSEWHEEL {
        app(|a| { a.scroll -= (m.wParam >> 16) as i16 as i32 * a.s(66) / 120; a.clamp(); });
        redraw(h);
        return true;
    }
    if m.message != WM_KEYDOWN { return false; }
    let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
    let (sel, recent, edit) = app(|a| (a.sel, a.recent, a.edit));
    match m.wParam as u16 {
        VK_ESCAPE => hide(h),
        VK_TAB => act(h, Spot::Tab(!recent)),
        VK_RETURN => act(h, Spot::Card(sel)),
        VK_DELETE if GetWindowTextLengthW(edit) == 0 => act(h, Spot::Remove(sel)),
        0x50 if ctrl => act(h, Spot::Pin(sel)),
        0x41 if ctrl => { SendMessageW(edit, EM_SETSEL, 0, -1); }
        k @ (VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT) => {
            app(|a| a.step(match k { VK_UP => -1, VK_DOWN => 1, VK_PRIOR => -6, _ => 6 }));
            redraw(h);
        }
        _ => return false,
    }
    true
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = || (lp as i16 as i32, (lp >> 16) as i16 as i32);
    match msg {
        WM_HOTKEY | SHOW => if IsWindowVisible(h) != 0 { hide(h) } else { open(h) },
        QUIT => { UnregisterHotKey(h, 1); RemoveClipboardFormatListener(h); PostQuitMessage(0); }
        WM_CLOSE => hide(h),
        WM_ACTIVATE if wp & 0xFFFF == 0 => hide(h),
        WM_CLIPBOARDUPDATE => { app(|a| a.tries = 0); SetTimer(h, READ, 60, None); }
        WM_TIMER if wp == READ => { KillTimer(h, READ); read_clipboard(h); }
        WM_TIMER if wp == KEY => try_hotkey(h),
        PICTURE_READY => {
            let new = std::mem::take(&mut *PICTURES.lock().unwrap());
            app(|a| { for c in new { a.store.add(c); } a.refresh(); });
            redraw(h);
        }
        WM_COMMAND if wp >> 16 == EN_CHANGE as usize => {
            let mut b = [0u16; 512];
            let n = GetWindowTextW(lp as HWND, b.as_mut_ptr(), b.len() as i32);
            let t = String::from_utf16_lossy(&b[..n as usize]).trim().encode_utf16().collect();
            app(|a| { (a.search, a.sel, a.scroll) = (t, 0, 0); a.refresh(); });
            redraw(h);
        }
        WM_CTLCOLOREDIT => {
            let (text, card) = app(|a| (a.pal.text, a.pal.card));
            SetTextColor(wp as HDC, text);
            SetBkColor(wp as HDC, card);
            SetDCBrushColor(wp as HDC, card);
            return GetStockObject(DC_BRUSH) as LRESULT;
        }
        WM_MOUSEMOVE => {
            let (x, y) = at();
            let (spot, changed) = app(|a| { let s = a.spot(x, y); (s, std::mem::replace(&mut a.hover, s) != s) });
            SetCursor(LoadCursorW(null_mut(), if spot == Spot::None { IDC_ARROW } else { IDC_HAND }));
            if changed {
                TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 });
                redraw(h);
            }
        }
        WM_MOUSELEAVE => { app(|a| a.hover = Spot::None); redraw(h); }
        WM_SETCURSOR if wp == h as usize => return 1, // set while the pointer moves
        WM_LBUTTONDOWN => { let (x, y) = at(); app(|a| a.press = a.spot(x, y)); }
        WM_LBUTTONUP => {
            let (x, y) = at();
            // only when pressed and let go on the same thing
            let hit = app(|a| { let s = a.spot(x, y); if std::mem::replace(&mut a.press, Spot::None) == s { s } else { Spot::None } });
            act(h, hit);
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(h, &mut ps);
            let (bmp, (w, ht)) = app(|a| (a.picture(dc), a.size()));
            let mem = CreateCompatibleDC(dc);
            let old = SelectObject(mem, bmp);
            BitBlt(dc, 0, 0, w, ht, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteDC(mem);
            DeleteObject(bmp);
            EndPaint(h, &ps);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}

// ---------- clipboard ----------

/// The open clipboard; closed when dropped.
struct Clipboard;
impl Clipboard {
    unsafe fn open(h: HWND) -> Option<Clipboard> { (OpenClipboard(h) != 0).then_some(Clipboard) }
    /// The bytes of a format that comes as plain memory.
    unsafe fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        let m = GetClipboardData(format);
        let p = if m.is_null() { null_mut() } else { GlobalLock(m) };
        if p.is_null() { return None; }
        let v = std::slice::from_raw_parts(p as *const u8, GlobalSize(m)).to_vec();
        GlobalUnlock(m);
        Some(v)
    }
}
impl Drop for Clipboard { fn drop(&mut self) { unsafe { CloseClipboard() }; } }

unsafe fn read_clipboard(h: HWND) {
    if GetClipboardSequenceNumber() == app(|a| a.own_seq) { return; } // our own paste
    let has = |f: u32| IsClipboardFormatAvailable(f) != 0;
    let named = |n: &str| RegisterClipboardFormatW(wide(n).as_ptr());
    // what password managers mark as private is not kept
    if has(named("ExcludeClipboardContentFromMonitorProcessing")) || has(named("Clipboard Viewer Ignore")) { return; }
    let Some(cb) = Clipboard::open(h) else {
        // another program holds the clipboard for a moment
        if app(|a| { a.tries += 1; a.tries }) < 8 { SetTimer(h, READ, 60, None); }
        return;
    };
    let allow = named("CanIncludeInClipboardHistory");
    if has(allow) && cb.bytes(allow).is_some_and(|b| b.len() >= 4 && b[..4] == [0; 4]) { return; }
    if has(CF_TEXT16) {
        let Some(b) = cb.bytes(CF_TEXT16) else { return };
        drop(cb);
        let t = units(&b).into_iter().take_while(|&c| c != 0).collect();
        if app(|a| { let new = a.store.add(Clip::text(t)); if new { a.refresh(); } new }) { redraw(h); }
    } else if has(CF_BITMAP) {
        let (bmp, mut b): (HBITMAP, BITMAP) = (GetClipboardData(CF_BITMAP), zeroed());
        if bmp.is_null() || GetObjectW(bmp, size_of::<BITMAP>() as i32, &mut b as *mut _ as _) == 0 || b.bmWidth as i64 * b.bmHeight as i64 > 60_000_000 { return; }
        let Some(img): Option<Image> = picture::from_hbitmap(bmp) else { return };
        drop(cb);
        // packing a big screenshot takes a moment: not on the window's thread
        let back = h as isize;
        thread::spawn(move || match picture::to_png(&img) {
            Some(png) => {
                PICTURES.lock().unwrap().push(Clip::png(png));
                PostMessageW(back as HWND, PICTURE_READY, 0, 0);
            }
            None => log("picture not kept"),
        });
    }
}

unsafe fn put(h: HWND, c: &Content) -> Result<(), &'static str> {
    let (format, bytes) = match c {
        Content::Text(t) => (CF_TEXT16, t.iter().chain(&[0]).flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>()),
        Content::Png(p) => (CF_DIB24, picture::to_dib(p).ok_or("the picture could not be read")?),
    };
    let _cb = (0..10).find_map(|_| Clipboard::open(h).or_else(|| { thread::sleep(Duration::from_millis(40)); None })).ok_or("the clipboard is busy")?;
    let m = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
    if m.is_null() { return Err("not enough memory"); }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), GlobalLock(m) as *mut u8, bytes.len());
    GlobalUnlock(m);
    EmptyClipboard();
    if SetClipboardData(format, m).is_null() { GlobalFree(m); return Err("the clipboard refused it"); }
    Ok(())
}

unsafe fn paste(h: HWND, c: &Content) {
    hide(h);
    if let Err(e) = put(h, c) { return log(&format!("paste failed: {e}")); }
    let target = app(|a| { a.own_seq = GetClipboardSequenceNumber(); a.target });
    if target.is_null() || SetForegroundWindow(target) == 0 { return; } // it is on the clipboard: Ctrl+V works
    let down = |k: u16| GetAsyncKeyState(k as i32) < 0;
    for _ in 0..60 {
        if ![VK_LWIN, VK_RWIN, VK_SHIFT, VK_MENU, VK_RETURN].into_iter().any(down) { break; }
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(60));
    if GetForegroundWindow() != target { return; }
    for (k, up) in [(VK_CONTROL, 0), (b'V' as u16, 0), (b'V' as u16, KEYEVENTF_KEYUP), (VK_CONTROL, KEYEVENTF_KEYUP)] { keybd_event(k as u8, 0, up, 0); }
}
