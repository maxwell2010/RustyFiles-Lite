//! Windows Shell integration for the main window, on its OLE STA thread.
//! Prepared native popups run on a dedicated STA. Shift uses the main STA. Handlers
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
        if wp.0 == 0
            && matches!(msg, WM_DRAWITEM | WM_MEASUREITEM)
            && crate::menu_theme::handle(msg, lp)
        {
            return LRESULT(1);
        }
        struct StyleSub(Option<HMENU>);
        impl Drop for StyleSub {
            fn drop(&mut self) {
                if let Some(menu) = self.0 {
                    crate::menu_theme::apply(menu);
                }
            }
        }
        let _after = StyleSub((msg == WM_INITMENUPOPUP).then_some(HMENU(wp.0 as _)));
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
        selection(&folder, hwnd, names)
    }
}
pub fn pointer(frame: &eframe::Frame, scale: f32) -> Option<eframe::egui::Pos2> {
    let RawWindowHandle::Win32(handle) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt).ok()?;
        windows::Win32::Graphics::Gdi::ScreenToClient(HWND(handle.hwnd.get() as _), &mut pt)
            .ok()
            .ok()?;
    }
    Some(eframe::egui::pos2(pt.x as f32 / scale, pt.y as f32 / scale))
}
pub fn drag(frame: &eframe::Frame, dir: &Path, names: &[String]) -> Result<()> {
    use windows::Win32::System::{
        Com::IDataObject,
        Ole::{DROPEFFECT_COPY, DROPEFFECT_MOVE},
    };
    let bad = || Error::from_hresult(E_FAIL);
    let RawWindowHandle::Win32(handle) = frame.window_handle().map_err(|_| bad())?.as_raw() else {
        return Err(bad());
    };
    let hwnd = HWND(handle.hwnd.get() as _);
    if names.is_empty() {
        return Err(bad());
    }
    for n in names {
        crate::files::valid_name(n).map_err(|_| bad())?;
        crate::files::check(&dir.join(n)).map_err(|_| bad())?;
    }
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(dir), None)?;
        let folder: IShellFolder = item.BindToHandler(None, &BHID_SFObject)?;
        let data: IDataObject = selection(&folder, hwnd, names)?;
        SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE)?;
    }
    Ok(())
}
fn selection<T: Interface>(folder: &IShellFolder, hwnd: HWND, names: &[String]) -> Result<T> {
    let bad = || Error::from_hresult(E_FAIL);
    unsafe {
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
    track(
        hwnd,
        dir,
        names,
        point,
        cm,
        menu,
        (can_add, can_paste),
        None,
    )
}
#[allow(clippy::too_many_arguments)]
fn track(
    hwnd: HWND,
    dir: &Path,
    names: &[String],
    point: POINT,
    cm: IContextMenu,
    menu: Menu,
    options: (bool, bool),
    owner: Option<HWND>,
) -> Result<Action> {
    let (can_add, can_paste) = options;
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
        let dark = owner.is_some();
        let _theme = dark.then(|| crate::menu_theme::install(hwnd, menu.0));
        if dark {
            let _ = SetForegroundWindow(hwnd);
        }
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
    invoke(&cm, owner.unwrap_or(hwnd), dir, names.len(), offset, point)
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
    Popup(POINT, bool, bool, Sender<Result<Action>>),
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
    pub fn popup(
        &self,
        frame: &eframe::Frame,
        point: eframe::egui::Pos2,
        add: bool,
        paste: bool,
    ) -> Receiver<Result<Action>> {
        let (tx, rx) = mpsc::channel();
        let mut pt = POINT {
            x: point.x.round() as _,
            y: point.y.round() as _,
        };
        if let Ok(RawWindowHandle::Win32(handle)) = frame.window_handle().map(|h| h.as_raw())
            && unsafe {
                windows::Win32::Graphics::Gdi::ClientToScreen(HWND(handle.hwnd.get() as _), &mut pt)
            }
            .as_bool()
        {
            let _ = self.tx.send(Request::Popup(pt, add, paste, tx));
        }
        rx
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

// Keep at most one live Shell session. An extension can expose different
// commands even for two files with the same suffix; never reuse an HMENU
// across different targets, selections, folder refreshes or clipboard states.
#[derive(PartialEq, Eq)]
pub struct Target {
    pub dir: PathBuf,
    pub names: Vec<String>,
    generation: u64,
    clipboard: u32,
}
impl Target {
    fn new(t: &crate::model::Tab, names: Vec<String>) -> Self {
        Self {
            dir: t.path.clone(),
            names,
            generation: t.generation,
            clipboard: unsafe {
                windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber()
            },
        }
    }
    pub fn selected(t: &crate::model::Tab) -> Self {
        Self::new(t, t.names())
    }
    pub fn hovered(t: &crate::model::Tab, entry: Option<usize>) -> Option<Self> {
        let Some(i) = entry else {
            return Some(Self::new(t, Vec::new()));
        };
        let e = &t.all[i];
        if e.is_symlink() || e.is_cloud_placeholder() {
            return None;
        }
        if t.selected.contains(&i) {
            if t.selected.len() > 128 {
                return None;
            }
            return Some(Self::selected(t));
        }
        Some(Self::new(t, vec![e.name.to_string()]))
    }
}
const DWELL: f64 = 0.030;
const MAX_AGE: f64 = 8.;
pub struct Preparation {
    target: Target,
    since: f64,
    session: Option<Session>,
}
impl Preparation {
    pub fn open(slot: &mut Option<Self>, target: &Target, now: f64) -> Option<Session> {
        let job = slot.take()?;
        if job.target != *target || now - job.since > MAX_AGE {
            return None;
        }
        let mut session = job.session?;
        session.poll();
        if session.loading || session.page.is_some() {
            Some(session)
        } else {
            None
        }
    }

    pub fn update(
        slot: &mut Option<Self>,
        target: Option<Target>,
        ctx: &Context,
        now: f64,
        immediate: bool,
        begin: impl FnOnce(&Target) -> Option<Session>,
    ) {
        let Some(target) = target else {
            *slot = None;
            return;
        };
        if slot.as_ref().is_none_or(|old| old.target != target) {
            *slot = Some(Self {
                target,
                since: now,
                session: None,
            });
        }
        let job = slot.as_mut().unwrap();
        let age = now - job.since;
        if age > MAX_AGE {
            job.session = None;
            if !immediate {
                return;
            }
            job.since = now;
        }
        if job.session.is_some() {
            return;
        }
        if !immediate && age < DWELL {
            ctx.request_repaint_after(Duration::from_secs_f64(DWELL - age));
            return;
        }
        job.session = begin(&job.target);
        ctx.request_repaint_after(Duration::from_secs_f64(MAX_AGE));
    }
}

// Pay the one-time COM extension initialization cost on the Shell thread.
// Query a tiny temporary JPEG, without touching user files or invoking commands.
fn warm_up() {
    let Ok(temp) = tempfile::tempdir() else {
        return;
    };
    let name = "preview.jpg";
    if image::RgbImage::new(1, 1)
        .save(temp.path().join(name))
        .is_ok()
        && let Ok(cm) = context(HWND::default(), temp.path(), &[name.to_owned()])
    {
        let _ = build(&cm, true, false);
    }
}
pub struct Loader(Sender<Work>);
impl Loader {
    pub fn start(preload: bool) -> Option<Self> {
        let (tx, rx) = mpsc::channel::<Work>();
        std::thread::Builder::new()
            .name("Shell menus".into())
            .spawn(move || {
                let Ok(_apt) = Apartment::start() else { return };
                if preload {
                    warm_up();
                }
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
            Some(Request::Popup(pt, add, paste, reply)) => {
                let result = (|| {
                    crate::files::check(&work.dir).map_err(|_| Error::from_hresult(E_FAIL))?;
                    for n in &work.names {
                        crate::files::check(&work.dir.join(n))
                            .map_err(|_| Error::from_hresult(E_FAIL))?;
                    }
                    // The popup must be owned by the STA that queried this menu.
                    struct Host(HWND);
                    impl Drop for Host {
                        fn drop(&mut self) {
                            unsafe {
                                let _ = DestroyWindow(self.0);
                            }
                        }
                    }
                    let host = Host(unsafe {
                        CreateWindowExW(
                            WS_EX_TOOLWINDOW,
                            w!("STATIC"),
                            None,
                            WS_POPUP,
                            pt.x,
                            pt.y,
                            0,
                            0,
                            None,
                            None,
                            None,
                            None,
                        )?
                    });
                    let result = track(
                        host.0,
                        &work.dir,
                        &work.names,
                        pt,
                        cm,
                        menu,
                        (add, paste),
                        Some(hwnd),
                    );
                    unsafe {
                        if GetForegroundWindow() == host.0 {
                            let _ = SetForegroundWindow(hwnd);
                        }
                    }
                    result
                })();
                let _ = reply.send(result);
                return Ok(());
            }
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
                    // A prepared selection can disappear while the menu is idle.
                    if crate::files::check(&work.dir).is_err()
                        || work
                            .names
                            .iter()
                            .any(|name| crate::files::check(&work.dir.join(name)).is_err())
                    {
                        return Err(Error::from_hresult(E_FAIL));
                    }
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

    fn target(name: &str) -> Target {
        Target {
            dir: "test".into(),
            names: vec![name.into()],
            generation: 1,
            clipboard: 9,
        }
    }
    fn ready(_: &Target) -> Option<Session> {
        let (tx, _) = mpsc::channel();
        let (pages, rx) = mpsc::channel();
        pages
            .send(Some(Page {
                title: String::new(),
                entries: vec![],
            }))
            .unwrap();
        Some(Session {
            tx,
            rx,
            page: None,
            loading: true,
            generation: 0,
        })
    }

    #[test]
    fn prefetch_debounces_and_delivers_the_full_first_page() {
        let ctx = Context::default();
        let mut slot = None;
        let skip = |_: &Target| -> Option<Session> { panic!("unexpected Windows request") };
        Preparation::update(&mut slot, Some(target("x.jpg")), &ctx, 0., false, skip);
        Preparation::update(&mut slot, Some(target("y.jpg")), &ctx, 0.1, false, skip);
        Preparation::update(&mut slot, Some(target("y.jpg")), &ctx, 0.11, false, skip);
        Preparation::update(&mut slot, Some(target("y.jpg")), &ctx, 0.16, false, ready);
        Preparation::update(&mut slot, Some(target("y.jpg")), &ctx, 0.2, true, skip);
        let s = Preparation::open(&mut slot, &target("y.jpg"), 0.25).unwrap();
        assert!(!s.loading && s.page.is_some());
        assert!(slot.is_none());
    }
    #[test]
    fn stale_menu_is_never_reused() {
        let ctx = Context::default();
        let mut slot = None;
        for i in 0..6 {
            Preparation::update(&mut slot, Some(target("x.jpg")), &ctx, 0., true, ready);
            let mut to = target("x.jpg");
            let mut now = 0.1;
            match i {
                0 => to.names = vec!["y.jpg".into()],
                1 => to.names.push("y.jpg".into()),
                2 => to.dir = "other".into(),
                3 => to.generation += 1,
                4 => to.clipboard += 1,
                _ => now = MAX_AGE + 0.5,
            }
            assert!(Preparation::open(&mut slot, &to, now).is_none());
        }
    }
    #[test]
    fn mouse_down_starts_work_that_click_can_reuse() {
        let ctx = Context::default();
        let mut slot = None;
        let (tx, _) = mpsc::channel();
        let (pages, rx) = mpsc::channel();
        Preparation::update(&mut slot, Some(target("x.jpg")), &ctx, 0., true, |_| {
            Some(Session {
                tx,
                rx,
                page: None,
                loading: true,
                generation: 0,
            })
        });
        let mut s = Preparation::open(&mut slot, &target("x.jpg"), 0.01).unwrap();
        assert!(s.loading);
        pages
            .send(Some(Page {
                title: "file".into(),
                entries: vec![],
            }))
            .unwrap();
        s.poll();
        assert_eq!(s.page.unwrap().title, "file");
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

#[test]
#[ignore = "requires Windows Shell OLE"]
fn drag_source_exposes_file_list() {
    use windows::Win32::System::{
        Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
        Ole::CF_HDROP,
    };
    let _ole = Apartment::start().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let names = vec![String::from("a.txt"), String::from("пример.txt")];
    for n in &names {
        std::fs::write(dir.path().join(n), b"drag").unwrap();
    }
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(dir.path()), None).unwrap();
        let folder: IShellFolder = item.BindToHandler(None, &BHID_SFObject).unwrap();
        let data: IDataObject = selection(&folder, HWND::default(), &names).unwrap();
        let spec = FORMATETC {
            cfFormat: CF_HDROP.0,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as _,
            ..Default::default()
        };
        data.QueryGetData(&spec).ok().unwrap();
    }
}
