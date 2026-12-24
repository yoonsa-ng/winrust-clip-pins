//! The clips and the pin file. Only pins reach the disk, encrypted for this Windows user (DPAPI). The file is the same
//! one the C# version wrote, so both can read each other's.
use crate::{log, picture::{self, Thumb}, wide};
use std::{fs, io, path::{Path, PathBuf}, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::{LocalFree, FILETIME},
    Globalization::{FindNLSStringEx, FIND_FROMSTART, NORM_IGNORECASE},
    Security::Cryptography::{CryptProtectData, CryptUnprotectData, NCryptUnprotectSecret, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    Storage::FileSystem::ReplaceFileW,
    System::SystemInformation::GetSystemTimeAsFileTime,
};

pub const MAX_TEXT: usize = 1024 * 1024; // UTF-16 units; a longer copy is not kept
const MAX_RECENT_TEXT: usize = 200;
const MAX_RECENT_IMAGES: usize = 20;
const MAGIC: &[u8] = b"CLIPPINS1";

/// Text stays UTF-16 as the clipboard gave it, so odd characters come back exactly.
#[derive(Clone, PartialEq)]
pub enum Content { Text(Vec<u16>), Png(Vec<u8>) }

pub struct Clip { pub content: Content, pub thumb: Option<Thumb>, pub pinned: bool, pub when: i64 }

impl Clip {
    pub fn text(t: Vec<u16>) -> Clip { Clip { content: Content::Text(t), thumb: None, pinned: false, when: now() } }
    pub fn png(b: Vec<u8>) -> Clip {
        let thumb = picture::thumb(&b);
        Clip { content: Content::Png(b), thumb, pinned: false, when: now() }
    }
    pub fn is_text(&self) -> bool { matches!(self.content, Content::Text(_)) }
}

/// .NET's DateTime.ToBinary() for a UTC time, the form the file keeps.
fn net_time(filetime: i64) -> i64 { (filetime + 504_911_232_000_000_000) | (1 << 62) }
fn now() -> i64 {
    let mut f = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    unsafe { GetSystemTimeAsFileTime(&mut f) };
    net_time((f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64)
}

pub fn blank(t: &[u16]) -> bool { char::decode_utf16(t.iter().copied()).all(|c| c.is_ok_and(char::is_whitespace)) }

/// Bytes as UTF-16 units.
pub fn units(b: &[u8]) -> Vec<u16> { b.as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p)).collect() }

fn bad(m: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, m) }

fn dpapi(data: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    let blob = |b: &[u8]| CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 };
    let (input, salt, mut out) = (blob(data), blob(MAGIC), CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() });
    unsafe {
        let ok = if protect { CryptProtectData(&input, null(), &salt, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) }
            else { CryptUnprotectData(&input, null_mut(), &salt, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
        if ok == 0 { return Err(io::Error::last_os_error()); }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        std::ptr::write_bytes(out.pbData, 0, out.cbData as usize);
        LocalFree(out.pbData as _);
        Ok(v)
    }
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if n > self.0.len() { return Err(bad("the pin file ends early")); }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn int(&mut self) -> io::Result<usize> {
        usize::try_from(i32::from_le_bytes(self.take(4)?.try_into().unwrap())).map_err(|_| bad("negative length"))
    }
}

fn read(file: &Path) -> io::Result<Vec<Clip>> {
    let plain = dpapi(&fs::read(file)?, false)?;
    let mut r = Reader(&plain);
    if r.take(MAGIC.len())? != MAGIC { return Err(bad("not a pin file")); }
    let mut v = vec![];
    for _ in 0..r.int()? {
        let when = i64::from_le_bytes(r.take(8)?.try_into().unwrap());
        let text = r.take(1)?[0] != 0;
        let n = r.int()?;
        let b = r.take(n)?;
        let mut c = if text { Clip::text(units(b)) } else { Clip::png(b.to_vec()) };
        (c.pinned, c.when) = (true, when);
        v.push(c);
    }
    Ok(v)
}

pub struct Store { pub items: Vec<Clip>, dir: PathBuf } // newest first

impl Store {
    pub fn new(dir: &Path) -> Store {
        let _ = fs::create_dir_all(dir);
        Store { items: vec![], dir: dir.into() }
    }
    pub fn pin_file(&self) -> PathBuf { self.dir.join("pins.dat") }
    fn beside(&self, ext: &str) -> PathBuf { self.dir.join(format!("pins.dat.{ext}")) }
    pub fn pins(&self) -> usize { self.items.iter().filter(|c| c.pinned).count() }

    /// Keeps a copy. False when it is blank, too long, or already pinned: a pin never moves because it was used.
    pub fn add(&mut self, c: Clip) -> bool {
        if let Content::Text(t) = &c.content { if t.len() > MAX_TEXT || blank(t) { return false; } }
        if let Some(i) = self.items.iter().position(|x| x.content == c.content) {
            if self.items[i].pinned { return false; }
            self.items.remove(i);
        }
        self.items.insert(0, c);
        let (mut text, mut images) = (0, 0);
        self.items.retain(|c| c.pinned || if c.is_text() { text += 1; text <= MAX_RECENT_TEXT } else { images += 1; images <= MAX_RECENT_IMAGES });
        true
    }

    pub fn clear_recent(&mut self) { self.items.retain(|c| c.pinned); }

    /// Places of the clips to show: one tab, or with a search both, pins first.
    pub fn view(&self, search: &[u16], recent: bool) -> Vec<usize> {
        if search.is_empty() { return (0..self.items.len()).filter(|&i| self.items[i].pinned != recent).collect(); }
        let mut v: Vec<usize> = (0..self.items.len()).filter(|&i| matches!(&self.items[i].content, Content::Text(t) if contains(t, search))).collect();
        v.sort_by_key(|&i| !self.items[i].pinned); // stable: newest first within each group
        v
    }

    pub fn save(&self) -> io::Result<()> {
        let mut b = MAGIC.to_vec();
        b.extend((self.pins() as i32).to_le_bytes());
        for c in self.items.iter().filter(|c| c.pinned) {
            let raw = match &c.content { Content::Text(t) => t.iter().flat_map(|u| u.to_le_bytes()).collect(), Content::Png(p) => p.clone() };
            b.extend(c.when.to_le_bytes());
            b.push(c.is_text() as u8);
            b.extend(i32::try_from(raw.len()).map_err(|_| bad("a pin is too large"))?.to_le_bytes());
            b.extend(raw);
        }
        let enc = dpapi(&b, true);
        b.fill(0);
        // write beside, then swap: a crash or a full disk never leaves half a file
        let (tmp, file) = (self.beside("new"), self.pin_file());
        let mut f = fs::File::create(&tmp)?;
        io::Write::write_all(&mut f, &enc?)?;
        f.sync_all()?;
        drop(f);
        if !file.exists() { return fs::rename(&tmp, &file); }
        let w = |p: &Path| wide(&p.to_string_lossy());
        if unsafe { ReplaceFileW(w(&file).as_ptr(), w(&tmp).as_ptr(), w(&self.beside("bak")).as_ptr(), 0, null(), null()) } == 0 { return Err(io::Error::last_os_error()); }
        Ok(())
    }

    /// False when there is no pin file yet (first start).
    pub fn load(&mut self) -> io::Result<bool> {
        let (file, bak) = (self.pin_file(), self.beside("bak"));
        if !file.exists() && !bak.exists() { return Ok(false); }
        let v = match read(&file) {
            Ok(v) => v,
            Err(e) => {
                log(&format!("pins.dat not readable ({e}), trying the backup"));
                if file.exists() { fs::copy(&file, self.beside("bad"))?; }
                read(&bak)?
            }
        };
        self.items.extend(v);
        Ok(true)
    }

    /// Adds the pins of Windows' own Win+V panel that are not here yet. Windows' files are only read.
    pub fn import_windows_pins(&mut self) -> usize {
        let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join(r"Microsoft\Windows\Clipboard\Pinned");
        let dirs = |p: &Path| fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect::<Vec<_>>();
        let mut found = vec![];
        for d in dirs(&root).iter().flat_map(|d| dirs(d)) {
            let Ok(b) = fs::read(d.join("VGV4dA==")) else { continue }; // "Text" in Base64
            let Some(b) = unprotect_windows(&b) else { log("one Windows pin skipped"); continue };
            let mut t: Vec<u16> = units(&b);
            while t.last() == Some(&0) { t.pop(); }
            if blank(&t) { continue; }
            let mut c = Clip::text(t);
            c.pinned = true;
            if let Some(d) = fs::metadata(&d).and_then(|m| m.modified()).ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()) {
                c.when = net_time((d.as_nanos() / 100) as i64 + 116_444_736_000_000_000);
            }
            found.push(c);
        }
        found.sort_by_key(|c| c.when);
        let mut n = 0;
        for c in found {
            match self.items.iter_mut().find(|x| x.content == c.content) {
                Some(old) if old.pinned => {}
                Some(old) => { old.pinned = true; n += 1; }
                None => { self.items.insert(0, c); n += 1; }
            }
        }
        n
    }
}

fn contains(t: &[u16], what: &[u16]) -> bool {
    !t.is_empty() && unsafe { FindNLSStringEx(null(), FIND_FROMSTART | NORM_IGNORECASE, t.as_ptr(), t.len() as i32, what.as_ptr(), what.len() as i32, null_mut(), null(), null(), 0) } >= 0
}

fn unprotect_windows(b: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut n) = (null_mut(), 0u32);
    unsafe {
        if NCryptUnprotectSecret(null_mut(), 0x40, b.as_ptr(), b.len() as u32, null(), null_mut(), &mut out, &mut n) != 0 { return None; }
        let v = std::slice::from_raw_parts(out, n as usize).to_vec();
        LocalFree(out as _);
        Some(v)
    }
}
