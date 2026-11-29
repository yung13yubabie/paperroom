// Keep Windows responsible for menu focus, shortcuts, contrast and screen edge placement.
// We only supply a panel color and semantic bitmaps to native string menu items.
use super::*;
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Symbol { Open, Edit, Link, Export, Remove }

fn symbol(title: &str) -> Option<Symbol> {
    let title = title.trim_start();
    // Exact action prefixes keep ordinary option labels and user-provided names unadorned.
    if ["移到垃圾桶", "移出白板", "移除連線", "移除這個形狀", "移除文字方塊"].iter().any(|s| title.starts_with(s)) {
        Some(Symbol::Remove)
    } else if ["還原筆記", "開啟子白板", "開啟 PDF 摘錄來源", "查看這張卡片的其他白板位置", "在集合中定位這張卡片"].iter().any(|s| title.starts_with(s)) {
        Some(Symbol::Open)
    } else if ["與另一張卡片連線", "定位連線另一端"].iter().any(|s| title.starts_with(s)) {
        Some(Symbol::Link)
    } else if ["重新命名", "設定文字屬性", "設定分區", "調整圖片卡大小", "移動或調整這個形狀", "編輯文字方塊", "編輯 Bases 卡片欄位"].iter().any(|s| title.starts_with(s)) {
        Some(Symbol::Edit)
    } else if ["另存歷史版本附件", "儲存此群組的背景圖片", "儲存此節點的附件"].iter().any(|s| title.starts_with(s)) {
        Some(Symbol::Export)
    } else { None }
}

const PANEL: u32 = color(248, 251, 249);
const ICONS: [Symbol; 5] = [Symbol::Open, Symbol::Edit, Symbol::Link, Symbol::Export, Symbol::Remove];
pub(super) const DIVIDER: (usize, &str) = (0, "");

struct Menu {
    handle: HMENU,
    background: HBRUSH,
    icons: [HBITMAP; 5],
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            // The live menu refers to the brush and bitmaps until it has been destroyed.
            DestroyMenu(self.handle);
            if !self.background.is_null() { DeleteObject(self.background); }
            for icon in self.icons {
                if !icon.is_null() { DeleteObject(icon); }
            }
        }
    }
}

unsafe fn permits_palette() -> bool {
    unsafe {
        let mut contrast: HIGHCONTRASTW = std::mem::zeroed();
        contrast.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
        let mut reading: BOOL = 0;
        let luminance = |c: u32| {
            ((c & 255) * 2126 + ((c >> 8) & 255) * 7152 + ((c >> 16) & 255) * 722) / 10000
        };
        // Never replace a dark menu background or light native menu text.
        if luminance(GetSysColor(COLOR_MENU)) < 160 || luminance(GetSysColor(COLOR_MENUTEXT)) > 96 {
            return false;
        }
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize,
            (&raw mut contrast).cast(), 0) != 0
            && contrast.dwFlags & HCF_HIGHCONTRASTON == 0
            && SystemParametersInfoW(SPI_GETSCREENREADER, 0, (&raw mut reading).cast(), 0) != 0
            && reading == 0
    }
}

fn bitmap_pixels(size: i32, icon: Symbol) -> Vec<u32> {
    let (strokes, tone): (&[&[(i32, i32)]], u32) = match icon {
        Symbol::Open => (&[&[(3,5),(3,12),(12,12),(12,9)], &[(7,4),(12,4),(12,7)], &[(7,9),(12,4)]], TEAL),
        Symbol::Edit => (&[&[(4,11),(3,13),(6,12),(12,6),(10,4),(4,11)], &[(8,6),(10,8)]], TEAL),
        Symbol::Link => (&[&[(6,6),(3,6),(2,8),(2,9),(3,11),(6,11)],
            &[(9,6),(12,6),(13,8),(13,9),(12,11),(9,11)], &[(5,8),(10,8)]], TEAL),
        Symbol::Export => (&[&[(8,3),(8,10)], &[(5,7),(8,10),(11,7)], &[(3,11),(3,13),(13,13),(13,11)]], TEAL),
        Symbol::Remove => (&[&[(4,5),(12,5)], &[(6,5),(6,3),(10,3),(10,5)],
            &[(5,7),(5,13),(11,13),(11,7)], &[(8,7),(8,11)]], AMBER),
    };
    // COLORREF is 00BBGGRR; a 32-bit DIB stores little-endian BGRA, with alpha.
    let pixel = 0xff000000 | ((tone & 0xff) << 16) | (tone & 0xff00) | ((tone >> 16) & 0xff);
    let mut bits = vec![0; (size * size) as usize];
    let radius = ((size - 16) / 23).max(0);
    for line in strokes {
        for pair in line.windows(2) {
            let scale = |v: i32| (v * size + 8) / 16;
            let (x0, y0, x1, y1) = (scale(pair[0].0), scale(pair[0].1), scale(pair[1].0), scale(pair[1].1));
            let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
            for i in 0..=steps {
                let x = x0 + (x1-x0)*i/steps;
                let y = y0 + (y1-y0)*i/steps;
                for yy in (y-radius).max(0)..=(y+radius).min(size-1) {
                    for xx in (x-radius).max(0)..=(x+radius).min(size-1) {
                        bits[(yy*size+xx) as usize] = pixel;
                    }
                }
            }
        }
    }
    bits
}

unsafe fn bitmap(size: i32, icon: Symbol) -> HBITMAP {
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size;
        info.bmiHeader.biHeight = -size;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut out = null_mut();
        let handle = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut out, null_mut(), 0);
        if !handle.is_null() && !out.is_null() {
            let pixels = bitmap_pixels(size, icon);
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), out.cast(), pixels.len());
            return handle;
        }
        if !handle.is_null() { DeleteObject(handle); }
        null_mut()
    }
}

impl Menu {
    unsafe fn create(items: &[(usize, &str)], decorate: bool, context: bool, dpi: u32) -> Option<Self> {
        unsafe {
            let handle = CreatePopupMenu();
            if handle.is_null() { return None; }
            let mut menu = Self { handle, background: null_mut(), icons: [null_mut(); 5] };
            if decorate {
                menu.background = CreateSolidBrush(PANEL);
                if !menu.background.is_null() {
                    let info = MENUINFO {
                        cbSize: std::mem::size_of::<MENUINFO>() as u32,
                        fMask: MIM_BACKGROUND,
                        hbrBack: menu.background,
                        ..std::mem::zeroed()
                    };
                    SetMenuInfo(handle, &info);
                }
            }
            let size = ((16 * dpi.clamp(96, 384) + 48) / 96) as i32;
            for (position, &(id, title)) in items.iter().enumerate() {
                if (id, title) == DIVIDER {
                    if AppendMenuW(handle, MF_SEPARATOR, 0, null()) == 0 { return None; }
                    continue;
                }
                if AppendMenuW(handle, MF_STRING, id, wide(&title.replace('&', "&&")).as_ptr()) == 0 {
                    return None;
                }
                if decorate && context
                    && let Some(kind) = symbol(title)
                    && let Some(index) = ICONS.iter().position(|&i| i == kind)
                {
                    if menu.icons[index].is_null() { menu.icons[index] = bitmap(size, kind); }
                    if !menu.icons[index].is_null() {
                        let info = MENUITEMINFOW {
                            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                            fMask: MIIM_BITMAP,
                            hbmpItem: menu.icons[index],
                            ..std::mem::zeroed()
                        };
                        // Keep the text item native; a cosmetic failure does not hide the command.
                        SetMenuItemInfoW(handle, position as u32, 1, &info);
                    }
                }
            }
            Some(menu)
        }
    }
}

pub(super) unsafe fn show(hwnd: HWND, anchor: HWND, point: Option<POINT>, items: &[(usize, &str)]) -> usize {
    unsafe {
        if items.is_empty() { return 0; }
        let Some(menu) = Menu::create(items, permits_palette(), point.is_some(), window_dpi(hwnd)) else { return 0; };
        let pt = point.unwrap_or_else(|| {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(anchor, &mut r);
            POINT { x: r.left, y: r.bottom + 3 }
        });
        TrackPopupMenu(menu.handle, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x, pt.y, 0, hwnd, null()) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_uses_native_commands_with_labels_bitmaps_and_separator() {
        unsafe {
            let entries = [(9, "定位連線另一端…"), DIVIDER, (1, "移出白板")];
            for themed in [false, true] {
                let menu = Menu::create(&entries, themed, true, 144).unwrap();
                assert_eq!(GetMenuItemCount(menu.handle), 3);
                for (position, id, label) in [(0, 9, "定位連線另一端…"), (2, 1, "移出白板")] {
                    let mut buffer = [0u16; 80];
                    let length = GetMenuStringW(menu.handle, position, buffer.as_mut_ptr(), 80, MF_BYPOSITION);
                    assert_eq!(GetMenuItemID(menu.handle, position as i32), id);
                    assert_eq!(String::from_utf16(&buffer[..length as usize]).unwrap(), label);
                    let mut info = MENUITEMINFOW {
                        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_BITMAP | MIIM_FTYPE,
                        ..std::mem::zeroed()
                    };
                    assert_ne!(GetMenuItemInfoW(menu.handle, position, 1, &mut info), 0);
                    assert_eq!(info.fType & MFT_OWNERDRAW, 0);
                    assert_eq!(!info.hbmpItem.is_null(), themed);
                }
                assert_ne!(GetMenuState(menu.handle, 1, MF_BYPOSITION) & MF_SEPARATOR, 0);
            if themed {
                let mut info = MENUINFO {
                    cbSize: std::mem::size_of::<MENUINFO>() as u32,
                    fMask: MIM_BACKGROUND,
                    ..std::mem::zeroed()
                };
                assert_ne!(GetMenuInfo(menu.handle, &mut info), 0);
                assert_eq!(info.hbrBack, menu.background);
                assert!(!info.hbrBack.is_null());
            }
            }
        }
    }

    #[test]
    fn symbols_remain_visible_within_dpi_pixel_bounds() {
        for size in [16, 24, 32, 64] {
            for kind in ICONS {
                let pixels = bitmap_pixels(size, kind);
                assert_eq!(pixels.len(), (size * size) as usize);
                assert_eq!(pixels[0], 0);
                assert!(pixels.iter().any(|p| (*p >> 24) == 255));
            }
        }
        assert!(symbol("未命名筆記").is_none());
    }
}
