//! A single Windows edit surface. Image objects carry opaque, per-editor tags;
//! database text, Markdown syntax, and original attachment bytes stay unchanged.
use super::*;
use std::ops::Range;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use crate::note_clipboard_image::{MAX_INLINE_IMAGES, local_image_id};

const MAX_TRACKED: usize = 96;
const MAX_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const EM_GETTEXTEX: u32 = WM_USER + 94;
const EM_GETTEXTLENGTHEX: u32 = WM_USER + 95;
const EM_PASTESPECIAL: u32 = WM_USER + 64;
const EM_SETUNDOLIMIT: u32 = WM_USER + 82;
const EM_STOPGROUPTYPING: u32 = WM_USER + 88;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BitmapPosition { cp: i32, tag: u32 }

unsafe extern "C" {
    fn paperroom_insert_bitmap(window: HWND, pixels: *const u8, width: u32, height: u32, tag: u32) -> i32;
    fn paperroom_note_bitmaps(window: HWND, out: *mut BitmapPosition, capacity: i32) -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn OleInitialize(reserved: *mut core::ffi::c_void) -> i32;
    fn OleUninitialize();
}

pub(super) struct OleScope;
impl OleScope {
    pub(super) fn start() -> Result<Self> {
        let code = unsafe { OleInitialize(null_mut()) };
        if code < 0 { return Err(format!("無法啟動 Windows 圖片編輯（{code:#010X}）。").into()); }
        Ok(Self)
    }
}
impl Drop for OleScope {
    fn drop(&mut self) { unsafe { OleUninitialize(); } }
}

unsafe extern "system" fn plain_clipboard(
    hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, id: usize, _: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(plain_clipboard), id);
        }
        // Do not bring arbitrary RTF/OLE packages from other apps into the
        // document. Ctrl+V with image pixels uses the bounded app decoder.
        if msg == WM_CHAR && w == 22 { return 0; }
        if msg == EM_PASTESPECIAL && w != 13 { return 0; }
        if msg == WM_PASTE
            || (msg == WM_KEYDOWN && ((w == b'V' as usize && GetKeyState(VK_CONTROL as i32) < 0)
                || (w == VK_INSERT as usize && GetKeyState(VK_SHIFT as i32) < 0)))
        {
            return DefSubclassProc(hwnd, EM_PASTESPECIAL, 13, 0); // CF_UNICODETEXT
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

pub(super) unsafe fn configure(hwnd: HWND) -> bool {
    unsafe {
        SendMessageW(hwnd, EM_EXLIMITTEXT, 0, (MAX_NOTE_BYTES * 2) as isize);
        SendMessageW(hwnd, EM_SETBKGNDCOLOR, 0, PAPER as isize);
        SendMessageW(hwnd, WM_USER + 69, 0, 1);
        SendMessageW(hwnd, EM_SETUNDOLIMIT, 32, 0);
        SetWindowSubclass(hwnd, Some(plain_clipboard), 1, 0) != 0
    }
}

#[derive(Default)]
pub(super) struct MixedEditor {
    // Held across native undo/redo and discarded when the document reloads.
    tokens: Vec<String>,
}

pub(super) struct Snapshot {
    pub(super) body: String, // CRLF, same coordinate space as the existing Markdown tooling.
    images: Vec<Span>,
    raw: Vec<u16>,
}
#[derive(Clone, Copy)]
struct Span { at: usize, len: usize }

impl Snapshot {
    fn cells(&self) -> impl Iterator<Item = usize> + '_ {
        let mut images = self.images.iter().peekable();
        self.raw.iter().enumerate().map(move |(i, ch)| {
            images.next_if(|span| span.at == i).map_or_else(
                || if matches!(ch, 13 | 10) { 2 } else { 1 }, |span| span.len,
            )
        })
    }
    pub(super) fn to_source(&self, at: usize) -> usize {
        self.cells().take(at).sum()
    }
    pub(super) fn to_native(&self, at: usize) -> Option<usize> {
        let mut offset = 0;
        for (i, len) in self.cells().enumerate() {
            if offset == at { return Some(i); }
            offset += len;
            if offset > at { return None; }
        }
        Some(self.raw.len())
    }

}

fn source_with_images(raw: Vec<u16>, objects: &[BitmapPosition], tokens: &[String]) -> Result<Snapshot> {
    let mut objects = objects.iter().peekable();
    let mut images = Vec::new();
    let mut result = Vec::with_capacity(raw.len().min(MAX_NOTE_BYTES));
    for (i, &ch) in raw.iter().enumerate() {
        if objects.peek().is_some_and(|obj| obj.cp < 0 || (obj.cp as usize) < i) {
            return Err("圖片位置與正文無法對應。原始筆記仍保留。".into());
        }
        if let Some(object) = objects.next_if(|obj| obj.cp as usize == i) {
            let marker = object.tag.checked_sub(1).and_then(|n| tokens.get(n as usize))
                .filter(|_| ch == 0xfffc).ok_or("無法解析編輯器圖片。原始筆記仍保留。")?;
            let start = result.len();
            result.extend(marker.encode_utf16());
            images.push(Span { at: i, len: result.len() - start });
        } else if ch == 13 || ch == 10 {
            result.extend([13, 10]);
        } else {
            result.push(ch);
        }
    }
    if objects.next().is_some() { return Err("編輯器圖片超出正文位置。原始筆記仍保留。".into()); }
    Ok(Snapshot { body: String::from_utf16(&result)?, images, raw })
}

pub(super) unsafe fn selection(hwnd: HWND) -> Range<usize> {
    let (mut first, mut last) = (0u32, 0u32);
    unsafe { SendMessageW(hwnd, EM_GETSEL, (&raw mut first) as usize, (&raw mut last) as isize); }
    first as usize..last as usize
}

fn native_len(text: &str) -> usize {
    text.replace("\r\n", "\n").encode_utf16().count()
}

fn bitmaps(hwnd: HWND) -> Result<Vec<BitmapPosition>> {
    let mut objects = [BitmapPosition::default(); MAX_INLINE_IMAGES + 1];
    let count = unsafe { paperroom_note_bitmaps(hwnd, objects.as_mut_ptr(), objects.len() as i32) };
    let mut positions = objects.get(..count as usize).ok_or("無法讀取編輯器圖片。")?.to_vec();
    positions.sort_unstable_by_key(|obj| obj.cp);
    Ok(positions)
}

impl MixedEditor {
    pub(super) unsafe fn clear(&mut self, hwnd: HWND) {
        unsafe {
            SendMessageW(hwnd, EM_SETSEL, 0, -1);
            SendMessageW(hwnd, EM_REPLACESEL, 0, wide("").as_ptr() as isize);
            SendMessageW(hwnd, EM_EMPTYUNDOBUFFER, 0, 0);
        }
        self.tokens.clear();
    }

    pub(super) unsafe fn snapshot(&self, hwnd: HWND) -> Result<Snapshot> {
        #[repr(C)] struct Length { flags: u32, codepage: u32 }
        #[repr(C)] struct Request { size: u32, flags: u32, codepage: u32, replacement: *const u8, used: *mut i32 }
        unsafe {
            let info = Length { flags: 0x0a, codepage: 1200 };
            let length = SendMessageW(hwnd, EM_GETTEXTLENGTHEX, (&raw const info) as usize, 0);
            if !(0..=(2 * MAX_NOTE_BYTES) as isize).contains(&length) {
                return Err("無法讀取編輯器長度。原始筆記仍保留。".into());
            }
            // Two extra UTF-16 units leave room for end/terminator even on older RichEdit.
            let mut units = vec![0u16; length as usize + 2];
            let request = Request { size: (2 * units.len()) as u32, flags: 4, codepage: 1200, replacement: null(), used: null_mut() };
            let n = SendMessageW(hwnd, EM_GETTEXTEX, (&raw const request) as usize, units.as_mut_ptr() as isize);
            if n < 0 || n as usize + 1 >= units.len() { return Err("無法完整讀取正文。原始筆記仍保留。".into()); }
            units.truncate(n as usize);
            source_with_images(units, &bitmaps(hwnd)?, &self.tokens)
        }
    }

    unsafe fn insert(&mut self, hwnd: HWND, marker: &str, pixels: image::RgbaImage) -> Result<()> {
        let tag = match self.tokens.iter().position(|s| s == marker) {
            Some(i) => i + 1,
            None if self.tokens.len() < MAX_TRACKED => { self.tokens.push(marker.to_owned()); self.tokens.len() },
            None => return Err("本次編輯的圖片記錄已滿，請儲存並重新開啟筆記。".into()),
        };
        let pixels = if pixels.width() > 360 || pixels.height() > 320 {
            image::DynamicImage::ImageRgba8(pixels).thumbnail(360, 320).into_rgba8()
        } else { pixels };
        let (w, h) = pixels.dimensions();
        let mut dib = Vec::with_capacity((w*h*4) as usize);
        for row in pixels.rows().rev() {
            for &image::Rgba([r, g, b, a]) in row {
                let over_white = |c: u8| (((c as u32 * a as u32) + 255 * (255 - a as u32) + 127) / 255) as u8;
                dib.extend([over_white(b), over_white(g), over_white(r), 0]);
            }
        }
        let hr = unsafe { paperroom_insert_bitmap(hwnd, dib.as_ptr(), w, h, tag as u32) };
        if hr < 0 {
            return Err(format!("無法在正文顯示圖片（{hr:#010X}）。").into());
        }
        Ok(())
    }

    pub(super) unsafe fn load(&mut self, hwnd: HWND, note: &Note, notebook: &Notebook) -> bool {
        use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
        if note.body.contains('\0') { return false; }
        let source = note_highlight_ui::editor_projection(&note.body);
        // Populate as Unicode plain text first. Only genuine local Markdown image
        // tokens are replaced; code examples, other attachments and markup remain literal.
        unsafe {
            self.clear(hwnd);
            // EM_REPLACESEL can sniff leading RTF even on a Unicode control.
            // Markdown must be streamed as literal UTF-16 text, never as formatting.
            const SF_TEXT: usize = 1;
            const SF_UNICODE: usize = 0x10;
            let utf16: Vec<u8> = source.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut bytes = utf16.as_slice();
            let mut data = EditStream {
                cookie: (&mut bytes as *mut &[u8]) as usize,
                error: 0,
                callback: Some(stream),
            };
            SendMessageW(hwnd, EM_STREAMIN, SF_TEXT | SF_UNICODE, &mut data as *mut _ as isize);
            if data.error != 0 || !bytes.is_empty() {
                return false;
            }
            let mut ranges = Vec::new();
            let mut candidate = None;
            for (event, range) in Parser::new_ext(&source, Options::ENABLE_GFM | Options::ENABLE_WIKILINKS
                | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH).into_offset_iter() {
                if ranges.len() == MAX_INLINE_IMAGES { break; }
                match event {
                    Event::Start(Tag::Image { dest_url, link_type: pulldown_cmark::LinkType::Inline, .. }) if candidate.is_none() => {
                        candidate = local_image_id(&dest_url).map(|key| (range, key.to_owned()));
                    }
                    Event::End(TagEnd::Image) => if let Some((span, token)) = candidate.take() {
                        ranges.push((span, token));
                    },
                    _ => {}
                }
            }
            let mut budget = MAX_ATTACHMENT_BYTES;
            let mut previous = 0;
            let mut cp = 0;
            for (range, token) in ranges {
                if range.start < previous { continue; }
                cp += native_len(&source[previous..range.start]);
                previous = range.end;
                let length = native_len(&source[range.clone()]);
                let decoded = notebook.inline_image_bytes(note.row.id, &token).ok().flatten()
                    .filter(|data| data.len() <= budget).and_then(|data| {
                        budget -= data.len();
                        crate::store::board_images::decode_image(&data).ok()
                    });
                if let Some(pixels) = decoded {
                    SendMessageW(hwnd, EM_SETSEL, cp, (cp + length) as isize);
                    if self.insert(hwnd, &source[range], pixels).is_ok() {
                        cp += 1;
                        continue;
                    }
                }
                cp += length;
            }
            SendMessageW(hwnd, EM_SETSEL, 0, 0);
            SendMessageW(hwnd, EM_SCROLLCARET, 0, 0);
            SendMessageW(hwnd, EM_EMPTYUNDOBUFFER, 0, 0);
            // If the native control truncated/corrupted anything, disable writing.
            self.snapshot(hwnd).is_ok_and(|snapshot| snapshot.body == source)
        }
    }

    pub(super) unsafe fn paste(&mut self, hwnd: HWND, note: i64, notebook: &mut Notebook, pixels: image::RgbaImage) -> Result<()> {
        unsafe {
            let positions = bitmaps(hwnd)?;
            let before = self.snapshot(hwnd)?;
            let span = selection(hwnd);
            let replacing = positions.iter().filter(|obj| span.contains(&(obj.cp as usize))).count();
            if positions.len().saturating_sub(replacing) >= MAX_INLINE_IMAGES {
                return Err("同一篇編輯區最多可顯示 6 張內嵌圖片。請先移除一張，或新增筆記。".into());
            }
            // Refuse before touching either the note or the undo stack.
            if before.body.len() > MAX_NOTE_BYTES.saturating_sub(160) {
                return Err("正文接近大小上限，無法在游標處插入圖片。".into());
            }
            if self.tokens.len() == MAX_TRACKED {
                return Err("本次編輯的圖片記錄已滿，請儲存並重新開啟筆記。".into());
            }
            let marker = notebook.stage_inline_clipboard_image(note, &pixels)?;
            SendMessageW(hwnd, EM_STOPGROUPTYPING, 0, 0);
            self.insert(hwnd, &marker, pixels)?;
            let next = span.start + 1;
            SendMessageW(hwnd, EM_SETSEL, next, next as isize);
            SendMessageW(hwnd, EM_SCROLLCARET, 0, 0);
            SendMessageW(hwnd, EM_STOPGROUPTYPING, 0, 0);
            Ok(())
        }
    }
}
