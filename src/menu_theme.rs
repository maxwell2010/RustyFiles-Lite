//! Native popup drawing. Keep IDs, submenu handles and third-party owner data intact.
use std::cell::RefCell;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::{
                DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED,
                ODS_SELECTED, ODT_MENU,
            },
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::*,
        },
    },
    core::{PWSTR, w},
};
thread_local! {static THEME:RefCell<Option<Theme>>=const{RefCell::new(None)};}
struct Row {
    text: Vec<u16>,
    shortcut: Vec<u16>,
    icon: HBITMAP,
    separator: bool,
    nested: bool,
    width: u32,
}
struct Theme {
    dpi: i32,
    font: HFONT,
    back: HBRUSH,
    hot: HBRUSH,
    line: HBRUSH,
    rows: Vec<Row>,
}
impl Drop for Theme {
    fn drop(&mut self) {
        unsafe {
            for obj in [
                self.font.into(),
                self.back.into(),
                self.hot.into(),
                self.line.into(),
            ] {
                let _ = DeleteObject(obj);
            }
        }
    }
}
pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        THEME.with(|t| t.take());
    }
}
pub fn install(hwnd: HWND, menu: HMENU) -> Guard {
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let font = CreateFontW(
            -14 * dpi / 96,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let brush = |bgr| CreateSolidBrush(COLORREF(bgr));
        THEME.with(|t| {
            t.replace(Some(Theme {
                dpi,
                font,
                back: brush(0x201c1d),
                hot: brush(0x40353e),
                line: brush(0x403b3e),
                rows: vec![],
            }))
        });
        apply(menu);
    }
    Guard
}
pub fn apply(menu: HMENU) {
    THEME.with(|slot| unsafe {
        let Ok(mut state) = slot.try_borrow_mut() else {
            return;
        };
        let Some(t) = state.as_mut() else { return };
        let _ = SetMenuInfo(
            menu,
            &MENUINFO {
                cbSize: size_of::<MENUINFO>() as _,
                fMask: MIM_BACKGROUND,
                hbrBack: t.back,
                ..Default::default()
            },
        );
        let dc = GetDC(None);
        let old = SelectObject(dc, t.font.into());
        for pos in 0..GetMenuItemCount(Some(menu)).max(0) as u32 {
            let mut buf = [0u16; 1024];
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as _,
                fMask: MIIM_FTYPE | MIIM_DATA | MIIM_STRING | MIIM_BITMAP | MIIM_SUBMENU,
                dwTypeData: PWSTR(buf.as_mut_ptr()),
                cch: 1024,
                ..Default::default()
            };
            let ok = GetMenuItemInfoW(menu, pos, true, &mut info);
            if ok.is_err()
                || info.dwItemData != 0
                || info.fType.0 & (MFT_OWNERDRAW | MFT_BITMAP).0 != 0
            {
                continue;
            }
            let icon = info.hbmpItem;
            if !icon.0.is_null() && (-1..=12).contains(&(icon.0 as isize)) {
                continue;
            }
            let separator = info.fType.contains(MFT_SEPARATOR);
            if !separator && (info.cch == 0 || info.cch >= 1023) {
                continue;
            }
            let mut parts = buf[..(info.cch as usize).min(1023)].splitn(2, |&c| c == 9);
            let text = parts.next().unwrap_or_default().to_vec();
            let shortcut = parts.next().unwrap_or_default().to_vec();
            let mut sz = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &buf[..(info.cch as usize).min(1023)], &mut sz);
            let width = (sz.cx + 80 * t.dpi / 96).clamp(230 * t.dpi / 96, 480 * t.dpi / 96) as u32;
            info.fMask = MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP;
            info.fType |= MFT_OWNERDRAW;
            info.hbmpItem = HBITMAP::default();
            info.dwItemData = BASE + t.rows.len();
            if SetMenuItemInfoW(menu, pos, true, &info).is_ok() {
                t.rows.push(Row {
                    text,
                    shortcut,
                    icon,
                    separator,
                    nested: !info.hSubMenu.0.is_null(),
                    width,
                });
            }
        }
        SelectObject(dc, old);
        ReleaseDC(None, dc);
    });
}
// Private integer cookies, never dereference data provided by a shell extension.
const BASE: usize = 0x52464c5400000000;
pub unsafe fn handle(msg: u32, lp: LPARAM) -> bool {
    if lp.0 == 0 {
        return false;
    }
    THEME.with(|slot| unsafe {
        let Ok(state) = slot.try_borrow() else {
            return false;
        };
        let Some(t) = state.as_ref() else {
            return false;
        };
        let px = |v: i32| v * t.dpi / 96;
        if msg == WM_MEASUREITEM {
            let m = &mut *(lp.0 as *mut MEASUREITEMSTRUCT);
            if m.CtlType != ODT_MENU {
                return false;
            }
            let Some(row) = t.rows.get(m.itemData.wrapping_sub(BASE)) else {
                return false;
            };
            m.itemWidth = row.width;
            m.itemHeight = px(if row.separator { 7 } else { 27 }) as _;
            return true;
        }
        if msg != WM_DRAWITEM {
            return false;
        }
        let d = &*(lp.0 as *const DRAWITEMSTRUCT);
        if d.CtlType != ODT_MENU {
            return false;
        }
        let Some(row) = t.rows.get(d.itemData.wrapping_sub(BASE)) else {
            return false;
        };
        let dc = d.hDC;
        let mut r = d.rcItem;
        FillRect(
            dc,
            &r,
            if d.itemState.0 & ODS_SELECTED.0 != 0 {
                t.hot
            } else {
                t.back
            },
        );
        if row.separator {
            r.left += px(9);
            r.right -= px(9);
            r.top += px(3);
            r.bottom = r.top + 1;
            FillRect(dc, &r, t.line);
            return true;
        }
        let save = SaveDC(dc);
        SelectObject(dc, t.font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(
            dc,
            COLORREF(if d.itemState.0 & (ODS_GRAYED.0 | ODS_DISABLED.0) != 0 {
                0x928b91
            } else {
                0xf6f2f5
            }),
        );
        let flags = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_HIDEPREFIX;
        r.left += px(10);
        if d.itemState.0 & ODS_CHECKED.0 != 0 {
            DrawTextW(dc, &mut [0x2713], &mut r, flags);
        } else if !row.icon.0.is_null() {
            let mut bm = BITMAP::default();
            if GetObjectW(
                row.icon.into(),
                size_of::<BITMAP>() as _,
                Some((&raw mut bm).cast()),
            ) != 0
            {
                let src = CreateCompatibleDC(Some(dc));
                let old = SelectObject(src, row.icon.into());
                let _ = AlphaBlend(
                    dc,
                    r.left,
                    r.top + px(5),
                    px(16),
                    px(16),
                    src,
                    0,
                    0,
                    bm.bmWidth,
                    bm.bmHeight,
                    BLENDFUNCTION {
                        BlendOp: 0,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: 1,
                    },
                );
                SelectObject(src, old);
                let _ = DeleteDC(src);
            }
        }
        r.left += px(24);
        if row.nested {
            let mut arrow = r;
            arrow.right -= px(16);
            DrawTextW(dc, &mut [0x203a], &mut arrow, flags | DT_RIGHT);
        }
        r.right -= px(28);
        if !row.shortcut.is_empty() {
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &row.shortcut, &mut size);
            DrawTextW(dc, &mut row.shortcut.clone(), &mut r, flags | DT_RIGHT);
            r.right -= size.cx + px(12);
        }
        DrawTextW(dc, &mut row.text.clone(), &mut r, flags);
        let _ = RestoreDC(dc, save);
        true
    })
}
