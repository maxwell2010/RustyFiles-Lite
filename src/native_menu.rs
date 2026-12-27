//! Windows Shell integration for the main window, on its OLE STA thread.
//! The dark menu loads on a separate STA. Shift opens TrackPopupMenuEx. Handlers
//! supply the display strings, icons, dynamic submenus and command IDs.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, path::Path};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            Com::CoTaskMemFree,
            Ole::{OleInitialize, OleUninitialize},
        },
        UI::{
            Shell::{Common::ITEMIDLIST, *},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, Interface, PCSTR, PCWSTR, PSTR, Result, w},
};

const FIRST: u32 = 1;
const LAST: u32 = 0x7fff;
const LITE: u32 = 0x8001;
const TAB: u32 = 0x8002;
const PASTE_LITE: u32 = 0x8003;
const REFRESH: u32 = 0x8004;
const SUBCLASS: usize = 0x52464c54;

pub struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);
impl Apartment {
    pub fn start() -> Result<Self> {
        unsafe {
            OleInitialize(None)?;
        }
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() }
    }
}

struct Pidl(*mut ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}
struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

struct Forward {
    v3: Option<IContextMenu3>,
    v2: Option<IContextMenu2>,
}
thread_local! {
    static HANDLER:RefCell<Option<Forward>>=const{RefCell::new(None)};
}

// Forward only menu messages. Never hold a RefCell borrow across COM calls:
// an extension can pump nested window messages.
unsafe extern "system" fn forward(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        if matches!(msg, WM_INITMENUPOPUP | WM_MENUCHAR)
            || (matches!(msg, WM_DRAWITEM | WM_MEASUREITEM) && wp.0 == 0)
        {
            let handler = HANDLER
                .try_with(|h| {
                    h.try_borrow()
                        .ok()
                        .and_then(|slot| slot.as_ref().map(|m| (m.v3.clone(), m.v2.clone())))
                })
                .ok()
                .flatten();
            if let Some((v3, v2)) = handler {
                if let Some(m) = v3 {
                    let mut result = LRESULT(0);
                    if m.HandleMenuMsg2(msg, wp, lp, Some(&mut result)).is_ok() {
                        return result;
                    }
                } else if let Some(m) = v2
                    && msg != WM_MENUCHAR
                    && m.HandleMenuMsg(msg, wp, lp).is_ok()
                {
                    return LRESULT(1);
                }
            }
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
struct Hook(HWND);
impl Hook {
    fn install(hwnd: HWND, cm: &IContextMenu) -> Result<Self> {
        let handler = Forward {
            v3: cm.cast().ok(),
            v2: cm.cast().ok(),
        };
        if HANDLER.with(|slot| slot.borrow().is_some()) {
            return Err(Error::from_hresult(E_FAIL));
        }
        unsafe {
            SetWindowSubclass(hwnd, Some(forward), SUBCLASS, 0).ok()?;
        }
        HANDLER.with(|slot| slot.replace(Some(handler)));
        Ok(Self(hwnd))
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = RemoveWindowSubclass(self.0, Some(forward), SUBCLASS);
        }
        HANDLER.with(|slot| slot.take());
    }
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Cancel,
    Lite,
    Tab,
    Rename,
    Recycle,
    Clipboard,
    PasteLite,
    Refresh,
    Done,
}

// Parse each leaf relative to exactly one validated folder. GetUIObjectOf
// requires relative PIDLs belonging to the same parent even for multi-select.
fn context(hwnd: HWND, dir: &Path, names: &[String]) -> Result<IContextMenu> {
    let bad = || Error::from_hresult(E_FAIL);
    if !crate::files::check(dir).is_ok_and(|m| m.is_dir()) {
        return Err(bad());
    }
    for name in names {
        crate::files::valid_name(name).map_err(|_| bad())?;
        crate::files::check(&dir.join(name)).map_err(|_| bad())?;
    }
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(dir), None)?;
        let folder: IShellFolder = item.BindToHandler(None, &BHID_SFObject)?;
        if names.is_empty() {
            return folder.CreateViewObject::<IContextMenu>(hwnd).or_else(|_| {
                let view: IShellView = folder.CreateViewObject(hwnd)?;
                view.GetItemObject(SVGIO_BACKGROUND)
            });
        }
        let mut ids = Vec::with_capacity(names.len());
        for name in names {
            let mut id = Pidl(std::ptr::null_mut());
            folder.ParseDisplayName(
                hwnd,
                None,
                &HSTRING::from(name),
                None,
                &mut id.0,
                std::ptr::null_mut(),
            )?;
            if id.0.is_null() {
                return Err(bad());
            }
            ids.push(id);
        }
        let children: Vec<_> = ids.iter().map(|p| p.0.cast_const()).collect();
        folder.GetUIObjectOf(hwnd, &children, None)
    }
}

fn build(cm: &IContextMenu, rename: bool, extended: bool) -> Result<Menu> {
    unsafe {
        let menu = Menu(CreatePopupMenu()?);
        let mut flags = CMF_NORMAL | CMF_EXPLORE | CMF_ASYNCVERBSTATE;
        if rename {
            flags |= CMF_CANRENAME;
        }
        if extended {
            flags |= CMF_EXTENDEDVERBS;
        }
        cm.QueryContextMenu(menu.0, 0, FIRST, LAST, flags).ok()?;
        if GetMenuItemCount(Some(menu.0)) <= 0 {
            return Err(Error::from_hresult(E_FAIL));
        }
        Ok(menu)
    }
}

fn verb(cm: &IContextMenu, offset: usize) -> String {
    let mut buf = [0u16; 256];
    if unsafe {
        cm.GetCommandString(
            offset,
            GCS_VERBW,
            None,
            PSTR(buf.as_mut_ptr().cast()),
            buf.len() as u32,
        )
    }
    .is_err()
    {
        return String::new();
    }
    let len = buf.iter().position(|&x| x == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase()
}

fn local(verb: &str, n: usize) -> Option<Action> {
    match verb {
        "rename" if n == 1 => Some(Action::Rename),
        "delete" if n > 0 => Some(Action::Recycle),
        "refresh" => Some(Action::Refresh),
        _ => None,
    }
}

pub fn show(
    frame: &eframe::Frame,
    dir: &Path,
    names: &[String],
    extended: bool,
    can_add: bool,
    can_paste: bool,
) -> Result<Action> {
    let Ok(RawWindowHandle::Win32(handle)) = frame.window_handle().map(|h| h.as_raw()) else {
        return Err(Error::from_hresult(E_FAIL));
    };
    let hwnd = HWND(handle.hwnd.get() as _);
    let mut point = POINT::default();
    unsafe {
        GetCursorPos(&mut point)?;
    }
    let cm = context(hwnd, dir, names)?;
    let menu = build(&cm, names.len() == 1, extended)?;
    let folder = names.len() == 1 && dir.join(&names[0]).is_dir();
    let id = unsafe {
        AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null())?;
        if names.is_empty() {
            AppendMenuW(menu.0, MF_STRING, REFRESH as usize, w!("Обновить\tF5"))?;
            if can_paste {
                AppendMenuW(
                    menu.0,
                    MF_STRING,
                    PASTE_LITE as usize,
                    w!("Вставить из Lite\tCtrl+V"),
                )?;
            }
        }
        if folder && can_add {
            AppendMenuW(
                menu.0,
                MF_STRING,
                TAB as usize,
                w!("Открыть в новой вкладке Lite"),
            )?;
        }
        AppendMenuW(
            menu.0,
            MF_STRING,
            LITE as usize,
            w!("Меню RustyFiles Lite\tAlt + ПКМ"),
        )?;
        let _hook = Hook::install(hwnd, &cm)?;
        TrackPopupMenuEx(
            menu.0,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            point.x,
            point.y,
            hwnd,
            None,
        )
        .0 as u32
    };
    let offset = match id {
        0 => return Ok(Action::Cancel),
        LITE => return Ok(Action::Lite),
        REFRESH if names.is_empty() => return Ok(Action::Refresh),
        PASTE_LITE if names.is_empty() && can_paste => return Ok(Action::PasteLite),
        TAB if folder && can_add => return Ok(Action::Tab),
        FIRST..=LAST => (id - FIRST) as usize,
        _ => return Err(Error::from_hresult(E_FAIL)),
    };
    invoke(&cm, hwnd, dir, names.len(), offset, point)
}
fn invoke(
    cm: &IContextMenu,
    hwnd: HWND,
    dir: &Path,
    n: usize,
    offset: usize,
    point: POINT,
) -> Result<Action> {
    let name = verb(cm, offset);
    if let Some(action) = local(&name, n) {
        return Ok(action);
    }
    let cwd = HSTRING::from(dir);
    // MAKEINTRESOURCE: the selected numeric offset is passed back to the
    // same Shell object. No parsing or construction of command lines.
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE | SEE_MASK_NOASYNC,
        hwnd,
        lpVerb: PCSTR(offset as _),
        lpVerbW: PCWSTR(offset as _),
        lpDirectoryW: PCWSTR(cwd.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: point,
        ..Default::default()
    };
    unsafe {
        cm.InvokeCommand((&raw const info).cast())?;
    }
    Ok(match name.as_str() {
        "cut" | "copy" => Action::Clipboard,
        "paste" | "pastelink" | "newfolder" | "undo" | "redo" => Action::Refresh,
        _ => Action::Done,
    })
}

// The regular dark menu is rendered by egui. Only owned text and indices
// cross threads. All COM objects, PIDLs and HMENUs stay on one OLE STA.
use eframe::egui::Context;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

pub struct Item {
    pub label: String,
    pub enabled: bool,
    pub nested: bool,
    pub checked: bool,
    pub separator: bool,
    index: i32,
    id: u32,
}
pub struct Page {
    pub title: String,
    pub entries: Vec<Item>,
}
enum Request {
    Enter(usize),
    Back,
    Invoke(usize, Sender<Result<Action>>),
}
pub struct Session {
    tx: Sender<Request>,
    rx: Receiver<Option<Page>>,
    pub page: Option<Page>,
    pub loading: bool,
    pub generation: u64,
}
impl Session {
    pub fn poll(&mut self) {
        if !self.loading {
            return;
        }
        match self.rx.try_recv() {
            Ok(page) => self.page = page,
            Err(mpsc::TryRecvError::Disconnected) => self.page = None,
            Err(mpsc::TryRecvError::Empty) => return,
        }
        self.generation += 1;
        self.loading = false;
    }
    pub fn browse(&mut self, index: Option<usize>) {
        self.loading = true;
        let _ = self.tx.send(index.map_or(Request::Back, Request::Enter));
    }
    pub fn invoke(&self, index: usize) -> Receiver<Result<Action>> {
        let (reply, rx) = mpsc::channel();
        let _ = self.tx.send(Request::Invoke(index, reply));
        rx
    }
}
struct Work {
    ctx: Context,
    owner: isize,
    dir: PathBuf,
    names: Vec<String>,
    requests: Receiver<Request>,
    pages: Sender<Option<Page>>,
}
pub struct Loader(Sender<Work>);
impl Loader {
    pub fn start() -> Option<Self> {
        let (tx, rx) = mpsc::channel::<Work>();
        std::thread::Builder::new()
            .name("Shell menus".into())
            .spawn(move || {
                let Ok(_apt) = Apartment::start() else { return };
                while let Some(work) = receive(&rx) {
                    let ctx = work.ctx.clone();
                    if matches!(
                        work.requests.try_recv(),
                        Err(mpsc::TryRecvError::Disconnected)
                    ) {
                        continue;
                    }
                    let _ = serve(&work);
                    drop(work);
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self(tx))
    }
    pub fn begin(
        &self,
        ctx: &Context,
        frame: &eframe::Frame,
        dir: PathBuf,
        names: Vec<String>,
    ) -> Option<Session> {
        let RawWindowHandle::Win32(handle) = frame.window_handle().ok()?.as_raw() else {
            return None;
        };
        let (tx, requests) = mpsc::channel();
        let (pages, rx) = mpsc::channel();
        self.0
            .send(Work {
                ctx: ctx.clone(),
                owner: handle.hwnd.get(),
                dir,
                names,
                requests,
                pages,
            })
            .ok()?;
        Some(Session {
            tx,
            rx,
            page: None,
            loading: true,
            generation: 0,
        })
    }
}
fn receive<T>(rx: &Receiver<T>) -> Option<T> {
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return None;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        match rx.recv_timeout(Duration::from_millis(32)) {
            Ok(request) => return Some(request),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}
fn clean_label(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.split('\t').next().unwrap_or("").chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            out.push(ch)
        } else if chars.peek() == Some(&'&') {
            out.push('&');
            chars.next();
        }
    }
    out.trim().to_owned()
}
fn entries(menu: HMENU) -> Vec<Item> {
    let mut rows = Vec::new();
    let mut separator = false;
    unsafe {
        for index in 0..GetMenuItemCount(Some(menu)) {
            let state = GetMenuState(menu, index as u32, MF_BYPOSITION);
            if state == u32::MAX {
                continue;
            }
            if state & MF_SEPARATOR.0 != 0 {
                separator = !rows.is_empty();
                continue;
            }
            let mut text = [0u16; 512];
            let len = GetMenuStringW(menu, index as u32, Some(&mut text), MF_BYPOSITION);
            if len <= 0 {
                continue;
            }
            let label = clean_label(&String::from_utf16_lossy(&text[..len as usize]));
            let nested = !GetSubMenu(menu, index).0.is_null();
            let id = GetMenuItemID(menu, index);
            if label.is_empty() || (!nested && !(FIRST..=LAST).contains(&id)) {
                continue;
            }
            rows.push(Item {
                index,
                id,
                label,
                nested,
                separator,
                checked: state & MF_CHECKED.0 != 0,
                enabled: state & (MF_GRAYED.0 | MF_DISABLED.0) == 0,
            });
            separator = false;
        }
    }
    rows
}
fn prioritize(items: &mut [Item]) {
    if let Some((_, tail)) = items.split_first_mut() {
        tail.sort_by_key(|item| {
            if !item.nested {
                return 2;
            }
            let name = item.label.to_lowercase();
            if name == "открыть с помощью" || name == "open with" {
                0
            } else if name == "7-zip" {
                1
            } else {
                2
            }
        });
    }
}
fn init_popup(cm: &IContextMenu, menu: HMENU, index: i32) {
    let wp = WPARAM(menu.0 as _);
    let lp = LPARAM(index as _);
    unsafe {
        if let Ok(v3) = cm.cast::<IContextMenu3>() {
            let mut out = LRESULT::default();
            let _ = v3.HandleMenuMsg2(WM_INITMENUPOPUP, wp, lp, Some(&mut out));
        } else if let Ok(v2) = cm.cast::<IContextMenu2>() {
            let _ = v2.HandleMenuMsg(WM_INITMENUPOPUP, wp, lp);
        }
    }
}
fn serve(work: &Work) -> Result<()> {
    let hwnd = HWND(work.owner as _);
    let cm = context(hwnd, &work.dir, &work.names)?;
    let menu = build(&cm, work.names.len() == 1, false)?;
    let mut stack = vec![(menu.0, String::new())];
    loop {
        let (current, title) = stack.last().unwrap();
        let mut items = entries(*current);
        if stack.len() == 1 {
            // Keep the extension's original position and verb ID even if the
            // most useful cascades are pinned above the scroll fold.
            prioritize(&mut items);
        }
        let keys = items
            .iter()
            .map(|item| (item.index, item.id, item.nested, item.enabled))
            .collect::<Vec<_>>();
        let page = Page {
            title: title.clone(),
            entries: items,
        };
        if work.pages.send(Some(page)).is_err() {
            return Ok(());
        }
        work.ctx.request_repaint();
        match receive(&work.requests) {
            None => return Ok(()),
            Some(Request::Back) => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            Some(Request::Enter(row)) => {
                if let Some(&(index, _, true, true)) = keys.get(row) {
                    let sub = unsafe { GetSubMenu(*current, index) };
                    if sub.0.is_null() {
                        return Err(Error::from_hresult(E_FAIL));
                    }
                    let mut buf = [0u16; 512];
                    let n = unsafe {
                        GetMenuStringW(*current, index as _, Some(&mut buf), MF_BYPOSITION)
                    };
                    let name = clean_label(&String::from_utf16_lossy(&buf[..n.max(0) as usize]));
                    init_popup(&cm, sub, index);
                    stack.push((sub, name));
                }
            }
            Some(Request::Invoke(row, reply)) => {
                if let Some(&(index, id, false, true)) = keys.get(row)
                    && unsafe { GetMenuItemID(*current, index) } == id
                {
                    let mut pt = POINT::default();
                    unsafe {
                        GetCursorPos(&mut pt)?;
                    }
                    let _ = reply.send(invoke(
                        &cm,
                        hwnd,
                        &work.dir,
                        work.names.len(),
                        (id - FIRST) as usize,
                        pt,
                    ));
                }
                return Ok(());
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_handlers_preserve_lite_dialogs() {
        assert_eq!(local("rename", 1), Some(Action::Rename));
        assert_eq!(local("delete", 3), Some(Action::Recycle));
        assert_eq!(local("rename", 2), None);
        assert_eq!(local("properties", 1), None);
        assert_eq!(local("openas", 1), None);
    }

    #[test]
    fn shell_labels_and_stable_ids() {
        assert_eq!(clean_label("&File && Tools\tCtrl+F"), "File & Tools");
        let mut rows = ["Открыть", "Редактор", "7-Zip", "Открыть с помощью"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| Item {
                index: i as i32,
                id: i as u32 + 10,
                label: name.into(),
                nested: i > 1,
                enabled: true,
                separator: false,
                checked: false,
            })
            .collect::<Vec<_>>();
        prioritize(&mut rows);
        assert_eq!(
            rows.iter().map(|r| (r.id, r.index)).collect::<Vec<_>>(),
            [(10, 0), (13, 3), (12, 2), (11, 1)]
        );
    }

    #[test]
    fn closed_menu_cannot_update_next_selection() {
        let make = || {
            let (tx, _) = mpsc::channel();
            let (sender, rx) = mpsc::channel();
            (
                sender,
                Session {
                    tx,
                    rx,
                    page: None,
                    loading: true,
                    generation: 0,
                },
            )
        };
        let (old, first) = make();
        drop(first);
        let (current, mut next) = make();
        assert!(old.send(None).is_err());
        next.poll();
        assert!(next.loading);
        current
            .send(Some(Page {
                title: "next".into(),
                entries: vec![],
            }))
            .unwrap();
        next.poll();
        assert_eq!(next.page.unwrap().title, "next");
    }

    // Shell extensions and available verbs vary by machine. Run only on a
    // desktop with a configured Shell, never invoke any third-party commands.
    #[test]
    #[ignore = "requires an interactive Windows Shell"]
    fn inspect_shell_menus() {
        let _apt = Apartment::start().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        for n in ["sample.txt", "тест.txt", "photo.jpg"] {
            std::fs::write(dir.join(n), b"example").unwrap();
        }
        std::fs::create_dir(dir.join("directory")).unwrap();
        for names in [
            vec!["photo.jpg"],
            vec!["sample.txt"],
            vec!["тест.txt", "sample.txt"],
            vec!["photo.jpg"],
            vec!["directory"],
            vec![],
        ] {
            let names = names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
            let start = std::time::Instant::now();
            let cm = context(HWND::default(), dir, &names).unwrap();
            let menu = build(&cm, names.len() == 1, false).unwrap();
            println!("Menu built in {:?}", start.elapsed());
            let mut rows = entries(menu.0);
            prioritize(&mut rows);
            assert!(!rows.is_empty());
            for row in rows.iter().filter(|row| {
                row.nested && (row.label == "7-Zip" || row.label == "Открыть с помощью")
            }) {
                let sub = unsafe { GetSubMenu(menu.0, row.index) };
                init_popup(&cm, sub, row.index);
                let choices = entries(sub);
                println!("{}: {} choices", row.label, choices.len());
            }
            let count = unsafe { GetMenuItemCount(Some(menu.0)) };
            let mut labels = vec![];
            for i in 0..count {
                let mut buf = [0u16; 160];
                let len = unsafe { GetMenuStringW(menu.0, i as _, Some(&mut buf), MF_BYPOSITION) };
                if len > 0 {
                    let id = unsafe { GetMenuItemID(menu.0, i) };
                    let v = if (FIRST..=LAST).contains(&id) {
                        verb(&cm, (id - FIRST) as usize)
                    } else {
                        String::new()
                    };
                    labels.push(format!(
                        "{} [{v}]",
                        String::from_utf16_lossy(&buf[..len as usize])
                    ));
                }
            }
            println!("{names:?} {count} {}", labels.join(" / "));
            assert!(!labels.is_empty());
        }
    }
}
