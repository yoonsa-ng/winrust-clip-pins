//! `--selftest <folder>`: made-up data in a separate folder; real pins are only counted.
use crate::{panel, picture, store::{Clip, Content, Store}};
use std::{fs, path::Path, ptr::null_mut};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, GetDC, ReleaseDC};

fn t(s: &str) -> Clip { Clip::text(s.encode_utf16().collect()) }
fn pin(mut c: Clip) -> Clip { c.pinned = true; c }
fn u(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
fn pins(s: &Store) -> Vec<Content> { s.items.iter().filter(|c| c.pinned).map(|c| c.content.clone()).collect() }

/// Loads the pins of a folder and saves them again (to compare the two versions' files).
pub fn resave(folder: &Path) -> i32 {
    let mut s = Store::new(folder);
    if s.load().is_ok_and(|f| f) && s.save().is_ok() { println!("{} pins", s.pins()); 0 } else { 1 }
}

pub fn run(folder: &Path) -> i32 {
    let mut fails = 0;
    let mut check = |what: &str, ok: bool| { fails += !ok as i32; println!("{}{what}", if ok { "ok    " } else { "FAIL  " }); };
    let mut s = Store::new(folder);
    check("first start is recognised", s.load().is_ok_and(|f| !f));
    for i in 0..60 { s.items.insert(0, pin(t(&format!("pinned sample {i}")))); }
    for i in 0..300 { s.add(t(&format!("recent sample {i}"))); }
    check("60 pins kept after 300 copies", s.pins() == 60);
    check("recent list stops at 200", s.items.len() - s.pins() == 200);
    check("newest recent copy is first", s.items[s.view(&[], true)[0]].content == t("recent sample 299").content);
    check("pinned tab holds only pins", s.view(&[], false).len() == 60 && s.view(&[], false).iter().all(|&i| s.items[i].pinned));
    check("a search lists pins first", s.view(&u("sample 5"), false).iter().map(|&i| !s.items[i].pinned).is_sorted());
    check("copying a pinned text adds nothing", !s.add(t("pinned sample 5")) && s.items.len() == 260);
    let before = pins(&s);
    for i in [59, 0, 30, 30] { s.add(Clip::text(match &before[i] { Content::Text(t) => t.clone(), _ => vec![] })); } // what a paste puts on the clipboard
    check("pins keep their order after being selected", pins(&s) == before);
    s.add(t("recent sample 200"));
    check("a repeat moves up without a double", s.items.len() == 260 && s.items[0].content == t("recent sample 200").content);
    check("search finds one pin in any case", s.view(&u("PINNED sample 42"), false).len() == 1);
    check("blank text is ignored", !s.add(t("  \r\n")) && !s.add(t("")));
    check("a too long text is ignored", !s.add(Clip::text(vec![97; crate::store::MAX_TEXT + 1])));
    for i in 0..25u8 { let mut c = t("x"); c.content = Content::Png(vec![i]); s.add(c); }
    check("recent pictures stop at 20", s.items.iter().filter(|c| !c.is_text()).count() == 20);
    s.items.retain(|c| c.is_text());
    let png = picture::sample();
    let dib = picture::to_dib(&png).unwrap_or_default();
    check("picture round trip", dib.len() == 40 + 320 * 3 * 90 && dib[40..43] == [0xB4, 0x82, 0x46]);
    s.items.insert(0, pin(Clip::png(png)));
    check("picture has a thumbnail", s.items[0].thumb.as_ref().is_some_and(|t| t.size() == (320, 90)));
    s.items.insert(0, pin(t("\u{D55C}\u{AE00} \u{1F600}\r\nline two")));
    s.items.insert(1, pin(Clip::text(vec![0xD800, 65]))); // half a character: some apps copy such text
    check("pins save, twice", s.save().is_ok() && s.save().is_ok());
    let raw = fs::read(s.pin_file()).unwrap_or_default();
    let holds = |w: &[u8]| raw.windows(w.len()).any(|x| x == w);
    check("file holds no readable text", !raw.is_empty() && !holds(b"sample") && !holds(&u("sample").iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<_>>()));
    let mut r = Store::new(folder);
    check("saved pins load", r.load().is_ok_and(|f| f));
    check("63 pins back, recent copies not on disk", r.items.len() == 63 && r.pins() == 63);
    check("same content, order and dates", pins(&r) == pins(&s) && r.items.iter().zip(s.items.iter().filter(|c| c.pinned)).all(|(a, b)| a.when == b.when));
    let good = fs::read(r.pin_file()).unwrap();
    let mut q = Store::new(folder);
    let _ = fs::write(r.pin_file(), [1, 2, 3]);
    check("damaged file: backup is used", q.load().is_ok_and(|f| f) && q.items.len() == 63);
    let _ = fs::write(folder.join("pins.dat.bak"), [4]);
    let mut z = Store::new(folder);
    check("both damaged: an error, nothing overwritten", z.load().is_err() && fs::read(r.pin_file()).unwrap() == [1, 2, 3]);
    let _ = fs::write(r.pin_file(), good);
    let mut w = Store::new(&folder.join("win"));
    let n = w.import_windows_pins();
    check(&format!("Windows pins import ({n})"), n > 0 && w.items.len() == n);
    check("second import adds none", w.import_windows_pins() == 0);
    s.items.remove(1);
    // the panel, drawn from the made-up data
    panel::install(s);
    let saved = unsafe {
        let screen = GetDC(null_mut());
        panel::app(|a| a.scale(1.5));
        let ok = [("pinned.png", false), ("recent.png", true)].into_iter().all(|(name, recent)| {
            let bmp = panel::app(|a| { a.switch(recent); a.picture(screen) });
            let png = picture::from_hbitmap(bmp).and_then(|i| picture::to_png(&i));
            DeleteObject(bmp);
            png.is_some_and(|p| fs::write(folder.join(name), p).is_ok())
        });
        ReleaseDC(null_mut(), screen);
        ok
    };
    check("panel draws", saved);
    println!("{}", if fails == 0 { "all passed".into() } else { format!("{fails} failed") });
    fails
}
