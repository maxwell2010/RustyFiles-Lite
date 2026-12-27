use crate::{
    Desk,
    files::{self, Action, Job},
    media::{self, Cache},
    model::{self, Tab},
};
use eframe::egui::*;
use rf_core::{
    Entry, SortDir, SortKey, format,
    panecompare::{Mark, Marks},
};
use std::os::windows::ffi::OsStrExt;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

const fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}
const BG: Color32 = rgb(0x101012);
const SURFACE: Color32 = rgb(0x151517);
const LINE: Color32 = rgb(0x2a292e);
const HOVER: Color32 = rgb(0x222225);
const SEL: Color32 = rgb(0x2b292e);
const TEXT: Color32 = rgb(0xf1eff2);
const SUB: Color32 = rgb(0xc3c1c6);
const MUTED: Color32 = rgb(0x99969f);
const LILAC: Color32 = rgb(0xe4acf0);
pub const BLUE: Color32 = LILAC;
pub const RED: Color32 = rgb(0xff9689);
pub const WHITE: Color32 = rgb(0x101012);
const TAGS: [(&str, Color32); 7] = [
    ("Красный", rgb(0xfa635a)),
    ("Оранжевый", rgb(0xf69748)),
    ("Жёлтый", rgb(0xfad949)),
    ("Зелёный", rgb(0x49cf76)),
    ("Синий", rgb(0x54a6f5)),
    ("Фиолетовый", rgb(0xb580ed)),
    ("Серый", MUTED),
];

pub fn style(ctx: &Context) {
    let mut s = Style {
        visuals: Visuals::dark(),
        ..Default::default()
    };
    s.spacing.interact_size.y = 30.;
    s.spacing.button_padding = vec2(10., 6.);
    s.spacing.item_spacing = vec2(7., 7.);
    s.visuals.window_fill = rgb(0x1e1e22);
    s.visuals.panel_fill = BG;
    s.visuals.extreme_bg_color = BG;
    s.visuals.selection.bg_fill = rgb(0x714677);
    s.visuals.selection.stroke = Stroke::new(1_f32, LILAC);
    s.text_styles
        .insert(TextStyle::Body, FontId::proportional(14.));
    s.text_styles
        .insert(TextStyle::Button, FontId::proportional(14.));
    ctx.set_theme(ThemePreference::Dark);
    ctx.set_style_of(Theme::Dark, s);
    let mut fonts = FontDefinitions::default();
    if let Some(dir) = std::env::var_os("WINDIR") {
        let base = PathBuf::from(dir).join("Fonts");
        for (face, file) in [
            ("icons", "SegoeIcons.ttf"),
            ("body", "segoeui.ttf"),
            ("strong", "seguisb.ttf"),
        ] {
            let Ok(bytes) =
                std::fs::read(base.join(file)).or_else(|_| std::fs::read(base.join("segmdl2.ttf")))
            else {
                continue;
            };
            fonts
                .font_data
                .insert(face.into(), FontData::from_owned(bytes).into());
            let mut list = fonts.families[&FontFamily::Proportional].clone();
            list.insert(0, face.into());
            fonts.families.insert(
                if face == "body" {
                    FontFamily::Proportional
                } else {
                    FontFamily::Name(face.into())
                },
                list,
            );
        }
    }
    for face in ["icons", "strong"] {
        let list = fonts.families[&FontFamily::Proportional].clone();
        fonts
            .families
            .entry(FontFamily::Name(face.into()))
            .or_insert(list);
    }
    ctx.set_fonts(fonts);
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(1.), h.max(1.)))
}
fn fill(ui: &Ui, r: Rect, c: Color32, radius: u8) {
    ui.painter().rect_filled(r, radius, c);
}
fn stroke(ui: &Ui, r: Rect, c: Color32, radius: u8) {
    ui.painter()
        .rect_stroke(r, radius, Stroke::new(1_f32, c), StrokeKind::Inside);
}
fn face(size: f32, bold: bool) -> FontId {
    if bold {
        FontId::new(size, FontFamily::Name("strong".into()))
    } else {
        FontId::proportional(size)
    }
}
fn line(ui: &Ui, r: Rect, s: impl ToString, size: f32, c: Color32, bold: bool) {
    let mut job = text::LayoutJob::simple_singleline(s.to_string(), face(size, bold), c);
    job.wrap.max_width = r.width();
    job.wrap.max_rows = 1;
    let galley = ui.fonts(|f| f.layout_job(job));
    let y = r.center().y - galley.size().y * 0.5;
    ui.painter()
        .with_clip_rect(r)
        .galley(pos2(r.left(), y), galley, c);
}
fn icon(ui: &Ui, r: Rect, code: u32, c: Color32, size: f32) {
    let font = FontId::new(size, FontFamily::Name("icons".into()));
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        char::from_u32(code).unwrap_or_default(),
        font,
        c,
    );
}
fn hit(ui: &mut Ui, r: Rect) -> Response {
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    ui.interact(r, id, Sense::click())
}
fn tool(ui: &mut Ui, r: Rect, code: u32, tip: &str, on: bool, enabled: bool) -> bool {
    let resp = hit(ui, r);
    if on || resp.hovered() && enabled {
        fill(
            ui,
            r,
            if code == 0xe8bb && r.width() > 30. {
                rgb(0xc42b1c)
            } else if on {
                SEL
            } else {
                HOVER
            },
            5,
        );
    }
    icon(
        ui,
        r,
        code,
        if !enabled {
            rgb(0x5e5c64)
        } else if on {
            LILAC
        } else {
            TEXT
        },
        if code == 0xe8bb || code == 0xe921 || code == 0xe922 {
            11.
        } else {
            15.
        },
    );
    resp.on_hover_text(tip).clicked() && enabled
}
fn named(ui: &mut Ui, r: Rect, word: &str, code: u32, active: bool) -> bool {
    let rr = hit(ui, r);
    if active || rr.hovered() {
        fill(ui, r, if active { SEL } else { HOVER }, 7);
    }
    icon(
        ui,
        rect(r.left() + 6., r.top(), 22., r.height()),
        code,
        if active { LILAC } else { TEXT },
        14.,
    );
    line(
        ui,
        rect(r.left() + 33., r.top(), r.width() - 34., r.height()),
        word,
        13.5,
        TEXT,
        false,
    );
    rr.clicked()
}
fn child(ui: &mut Ui, r: Rect, id: impl std::hash::Hash) -> Ui {
    let mut u = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    u.set_clip_rect(r.intersect(ui.clip_rect()));
    u.spacing_mut().item_spacing = Vec2::ZERO;
    u
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileCommand {
    Open,
    NewTab,
    Cut,
    Copy,
    PathText,
    Rename,
    Tag,
    Info,
    Trash,
    New,
    Paste,
    Refresh,
    View,
    Hidden,
}

type Running = (
    Receiver<windows::core::Result<crate::native_menu::Action>>,
    PathBuf,
    Vec<String>,
);
type Output<T> = Receiver<Result<T, String>>;
#[derive(Default)]
pub struct Shell {
    pub menu: Option<Pos2>,
    pub drag: Option<(PathBuf, Vec<String>)>,
    pub drop_point: Option<Pos2>,
    pub drop_folder: Option<PathBuf>,
    pub hover_preview: bool,
    hover_since: Option<(Id, f64)>,
    hovered: bool,
    pub end_drag: bool,
    preview: Option<(String, Output<crate::archive::Preview>)>,
    document: Option<(String, crate::archive::Preview)>,
    pub windows_menu: bool,
    pub native_dark: bool,
    pub waiting: Option<(
        Pos2,
        crate::native_menu::Target,
        crate::native_menu::Session,
    )>,
    pub popup_position: Option<Pos2>,
    pub preload: bool,
    pub hover_target: Option<crate::native_menu::Target>,
    pub prepared: Option<crate::native_menu::Preparation>,
    pub native_available: bool,
    pub loader: Option<crate::native_menu::Loader>,
    pub session: Option<crate::native_menu::Session>,
    pub running: Option<Running>,
    pub native_request: Option<(Pos2, bool)>,
    pub split: bool,
    pub gallery: bool,
    pub details: bool,
    pub collapsed: bool,
    pub settings: bool,
    pub address: bool,
    pub search: bool,
    pub clipboard: Option<(Action, PathBuf, Vec<String>)>,
    pub cache: Cache,
    pub tags: HashMap<PathBuf, usize>,
    pub tag: Option<usize>,
    pub show_tags: bool,
    pub bench: Option<Output<[[f64; 4]; 2]>>,
    pub results: Vec<[f64; 4]>,
    pub calc: Option<(PathBuf, Output<String>)>,
    pub values: HashMap<PathBuf, String>,
    pub space: Vec<(PathBuf, u64, u64)>,
    pub pinned: Vec<(String, PathBuf, u32)>,
    pub tile: f32,
    pub auto_gallery: bool,
    pub seen: Option<PathBuf>,
}

impl Shell {
    fn open_archive_file(&mut self, ctx: &Context, path: PathBuf) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let texture_ctx = ctx.clone();
        self.preview = Some((
            name,
            model::run(ctx, move || crate::archive::preview(&path, &texture_ctx)),
        ));
    }
    pub fn new(drives: &[PathBuf]) -> Self {
        let mut s = Self {
            tile: 177.,
            native_dark: true,
            hover_preview: true,
            auto_gallery: true,
            ..Self::default()
        };
        let base = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_default();
        s.pinned.push(("Главная".into(), base.clone(), 0xe80f));
        for (folder, title, id) in [
            ("Desktop", "Рабочий стол", 0xe7f4),
            ("Downloads", "Загрузки", 0xe896),
            ("Documents", "Документы", 0xe8a5),
            ("Pictures", "Изображения", 0xe8b9),
            ("Music", "Музыка", 0xec4f),
            ("Videos", "Видео", 0xe714),
        ] {
            let mut path = base.join(folder);
            if !path.is_dir()
                && let Some(cloud) = std::env::var_os("OneDrive")
            {
                for sub in [folder, title] {
                    let p = PathBuf::from(&cloud).join(sub);
                    if p.is_dir() {
                        path = p;
                        break;
                    }
                }
            }
            if path.is_dir() {
                s.pinned.push((title.into(), path, id));
            }
        }
        s.measure(drives);
        s
    }
    pub fn measure(&mut self, drives: &[PathBuf]) {
        self.space = drives
            .iter()
            .map(|d| {
                let (mut free, mut total) = (0, 0);
                let name: Vec<_> = d.as_os_str().encode_wide().chain([0]).collect();
                unsafe {
                    GetDiskFreeSpaceExW(name.as_ptr(), &mut free, &mut total, std::ptr::null_mut());
                }
                (d.clone(), free, total)
            })
            .collect();
    }
}

// Keep the background independent of the desktop wallpaper.
fn surface(ui: &Ui, r: Rect, settings: bool) {
    let mut mesh = Mesh::default();
    let cols = 36;
    for row in 0..=24 {
        for col in 0..=cols {
            let u = col as f32 / cols as f32;
            let v = row as f32 / 24.;
            let glow = |x: f32, y: f32, sx: f32, sy: f32| {
                (-((u - x) / sx).powi(2) - ((v - y) / sy).powi(2)).exp()
            };
            let color = if settings {
                let blue = glow(0.39, 0.49, 0.3, 0.65);
                let amber = glow(0.94, 0.04, 0.23, 0.28);
                Color32::from_rgb(
                    28 + (7. * blue + 34. * amber) as u8,
                    28 + (10. * blue + 13. * amber) as u8,
                    32 + (20. * blue + 5. * amber) as u8,
                )
            } else {
                let light = (8. * glow(0.29, 0.44, 0.26, 0.5)
                    + 6. * glow(0.4, 0.8, 0.13, 0.65)
                    + 4. * glow(0., 0.35, 0.38, 0.28)) as u8;
                Color32::from_rgb(13 + light, 13 + light, 14 + light)
            };
            mesh.colored_vertex(r.min + r.size() * vec2(u, v), color);
            if col > 0 && row > 0 {
                let i = row * (cols + 1) + col;
                mesh.add_triangle(i - cols - 2, i - 1, i);
                mesh.add_triangle(i - cols - 2, i, i - cols - 1);
            }
        }
    }
    ui.painter().add(mesh);
}

fn menu_glyph(name: &str, nested: bool) -> u32 {
    let s = name.to_lowercase();
    if s.contains("zip") || s.contains("архив") {
        0xf012
    } else if s.contains("помощ") || s.contains("open with") {
        0xe8e5
    } else if s.contains("печать") || s == "print" {
        0xe749
    } else if s.contains("copilot") {
        0xe99a
    } else if s.contains("paint") || s.contains("изменить") || s.contains("edit") {
        0xe70f
    } else if s.contains("копир") || s == "copy" {
        0xe8c8
    } else if s.contains("свойств") || s == "properties" {
        0xe946
    } else if s.contains("удал") || s == "delete" {
        0xe74d
    } else if s.contains("терминал") || s.contains("bash") {
        0xe756
    } else if s.contains("открыть") || s == "open" {
        0xe8e5
    } else if nested {
        0xe8b7
    } else {
        0xe71d
    }
}
fn menu_row(
    ui: &mut Ui,
    w: f32,
    glyph: u32,
    text: &str,
    enabled: bool,
    nested: bool,
    checked: bool,
) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 32.), Sense::click());
    if resp.hovered() && enabled {
        fill(ui, r, rgb(0x353239), 5);
    }
    icon(
        ui,
        rect(r.left() + 6., r.top(), 24., 32.),
        if checked { 0xe73e } else { glyph },
        if enabled { LILAC } else { MUTED },
        15.,
    );
    let label = rect(
        r.left() + 35.,
        r.top(),
        w - if nested { 62. } else { 42. },
        32.,
    );
    line(
        ui,
        label,
        text,
        13.8,
        if enabled { TEXT } else { MUTED },
        false,
    );
    if nested {
        icon(
            ui,
            rect(r.right() - 23., r.top(), 20., 32.),
            0xe76c,
            SUB,
            11.,
        );
    }
    let clicked = resp.clicked();
    if ui
        .painter()
        .layout_no_wrap(text.to_owned(), face(13.8, false), TEXT)
        .size()
        .x
        > label.width()
    {
        resp.on_hover_text(text);
    }
    enabled && clicked
}
fn file_icon(ui: &Ui, r: Rect, e: &Entry, big: bool) {
    let (id, col) = if e.is_dir() {
        (0xe8d5, rgb(0xffcf67))
    } else {
        match e.ext.as_ref() {
            "png" | "jpg" | "jpeg" | "webp" | "bmp" => (0xe91b, rgb(0x84b9ee)),
            "xlsx" | "csv" | "xls" => (0xe9f9, rgb(0x64cca1)),
            "pdf" => (0xea90, rgb(0xf38b80)),
            "mp4" | "mkv" => (0xe714, LILAC),
            "mp3" | "wav" => (0xec4f, LILAC),
            "zip" | "7z" | "rar" => (0xf012, rgb(0xe2ba77)),
            _ => (0xe8a5, rgb(0xa6c8ed)),
        }
    };
    icon(ui, r, id, col, if big { 48. } else { 15. });
}
fn kind(e: &Entry) -> String {
    if e.is_symlink() {
        "Ссылка".into()
    } else if e.is_dir() {
        "Папка".into()
    } else if e.ext.is_empty() {
        "Файл".into()
    } else {
        format!("Файл {}", e.ext.to_uppercase())
    }
}
fn thumb(ui: &Ui, r: Rect, photo: &media::Photo) {
    let size = photo.texture.size_vec2();
    let ratio = (r.width() / size.x).min(r.height() / size.y);
    let area = Rect::from_center_size(r.center(), size * ratio);
    Image::new(&photo.texture)
        .corner_radius(3)
        .paint_at(ui, area);
}
fn diff(m: Mark) -> (&'static str, Color32) {
    match m {
        Mark::Unique => ("Только здесь", LILAC),
        Mark::Newer => ("Новее", rgb(0x6fd4ad)),
        Mark::Older => ("Старее", MUTED),
        _ => ("Различия", RED),
    }
}

fn window_edges(ctx: &Context, r: Rect) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(p) = ctx.pointer_hover_pos() else {
        return;
    };
    use ResizeDirection::*;
    let (l, t, b, a) = (
        p.x < 5.,
        p.y < 5.,
        p.y > r.bottom() - 5.,
        p.x > r.right() - 5.,
    );
    let (dir, mouse) = match (l, t, b, a) {
        (true, true, _, _) => (NorthWest, CursorIcon::ResizeNwSe),
        (_, _, true, true) => (SouthEast, CursorIcon::ResizeNwSe),
        (true, _, true, _) => (SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (NorthEast, CursorIcon::ResizeNeSw),
        (true, _, _, _) => (West, CursorIcon::ResizeHorizontal),
        (_, _, _, true) => (East, CursorIcon::ResizeHorizontal),
        (_, true, _, _) => (North, CursorIcon::ResizeVertical),
        (_, _, true, _) => (South, CursorIcon::ResizeVertical),
        _ => return,
    };
    ctx.set_cursor_icon(mouse);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

impl Desk {
    fn chrome(&mut self, ui: &mut Ui, w: f32, focus: Option<&str>) {
        let ctx = ui.ctx().clone();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if tool(
            ui,
            rect(8., 6., 32., 29.),
            0xe89f,
            "Боковая панель",
            false,
            true,
        ) {
            self.shell.collapsed = !self.shell.collapsed;
        }
        let pane = &mut self.panes[self.active];
        let count = pane.tabs.len();
        let width = ((w - 258.) / count as f32).min(219.);
        let mut x = 47.;
        let mut remove = None;
        for (i, t) in pane.tabs.iter().enumerate() {
            let active = pane.index == i && !self.shell.settings;
            let r = rect(x, 6., width, 32.);
            let rr = hit(ui, rect(x, 6., width - 28., 32.));
            if active || rr.hovered() {
                fill(ui, r, if active { rgb(0x242427) } else { HOVER }, 7);
                stroke(ui, r, if active { rgb(0x55535a) } else { LINE }, 7);
            }
            icon(ui, rect(x + 5., 6., 25., 32.), 0xe8b7, LILAC, 14.);
            line(
                ui,
                rect(x + 32., 6., width - 62., 32.),
                t.title(),
                13.5,
                TEXT,
                false,
            );
            if rr.on_hover_text(t.path.display().to_string()).clicked() {
                pane.index = i;
                self.shell.settings = false;
                self.shell.tag = None;
            }
            if tool(
                ui,
                rect(x + width - 27., 10., 24., 24.),
                0xe8bb,
                "Закрыть вкладку",
                false,
                true,
            ) {
                remove = Some(i);
            }
            x += width + 3.;
        }
        if let Some(i) = remove {
            if count > 1 {
                pane.close(i);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        ui.painter().circle(
            pos2(x + 16.5, 21.5),
            13.,
            HOVER,
            Stroke::new(1_f32, rgb(0x47474a)),
        );
        if tool(
            ui,
            rect(x + 2., 7., 29., 29.),
            0xe710,
            "Новая вкладка   Ctrl+T",
            false,
            count < 8,
        ) {
            pane.add(&ctx);
            self.shell.settings = false;
        }
        let drag = ui.interact(
            rect(x + 36., 5., w - x - 175., 34.),
            Id::new("drag"),
            Sense::click_and_drag(),
        );
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        for (i, id, title, cmd) in [
            (0, 0xe921, "Свернуть", ViewportCommand::Minimized(true)),
            (
                1,
                if maximized { 0xe923 } else { 0xe922 },
                "Размер окна",
                ViewportCommand::Maximized(!maximized),
            ),
            (2, 0xe8bb, "Закрыть", ViewportCommand::Close),
        ] {
            if tool(
                ui,
                rect(w - 132. + i as f32 * 42., 5., 42., 31.),
                id,
                title,
                false,
                true,
            ) {
                ctx.send_viewport_cmd(cmd);
            }
        }
        let tab = pane.tab();
        let dy = if self.shell.gallery && !self.shell.settings {
            7.
        } else {
            0.
        };
        for (i, code, tip, on) in [
            (
                0,
                0xe72b,
                "Назад",
                !tab.back.is_empty() || self.shell.settings,
            ),
            (1, 0xe72a, "Вперёд", !tab.forward.is_empty()),
            (2, 0xe74a, "Вверх", tab.path.parent().is_some()),
            (3, 0xe72c, "Обновить   F5", true),
        ] {
            if tool(
                ui,
                rect(8. + i as f32 * 35., 47. - dy, 32., 32.),
                code,
                tip,
                false,
                on,
            ) {
                if !self.shell.settings {
                    match i {
                        0 | 1 => tab.travel(&ctx, i == 0),
                        2 => tab.navigate(&ctx, tab.path.parent().unwrap().to_owned()),
                        _ => tab.refresh(&ctx),
                    }
                }
                self.shell.settings = false;
                self.shell.tag = None;
            }
        }
        let r = rect(154., 45. - dy, w - 174., 36.);
        fill(ui, r, rgb(0x101012), 17);
        stroke(ui, r, LINE, 17);
        if tool(
            ui,
            rect(161., 48. - dy, 29., 30.),
            0xe80f,
            "Главная",
            false,
            true,
        ) {
            tab.navigate(&ctx, self.shell.pinned[0].1.clone());
            self.shell.settings = false;
            self.shell.tag = None;
        }
        if self.shell.settings {
            line(
                ui,
                rect(199., 45. - dy, 400., 36.),
                "Настройки    /    Тест скорости",
                14.,
                TEXT,
                true,
            );
            if tool(
                ui,
                rect(w - 57., 48. - dy, 29., 29.),
                0xe8bb,
                "Вернуться к файлам   Esc",
                false,
                true,
            ) {
                self.shell.settings = false;
            }
            return;
        }
        let mut focus = focus;
        if tool(
            ui,
            rect(w - 57., 48. - dy, 29., 29.),
            0xe721,
            "Фильтр   Ctrl+F",
            self.shell.search || !tab.filter.query.is_empty(),
            true,
        ) {
            if self.shell.search {
                self.shell.search = false;
                tab.filter.query.clear();
                tab.rebuild();
            } else {
                focus = Some("filter");
            }
        }
        if let Some(f) = focus {
            self.shell.address = f == "path";
            self.shell.search = f == "filter";
        }
        if self.shell.address || self.shell.search {
            let search = self.shell.search;
            let text = if search {
                &mut tab.filter.query
            } else {
                &mut tab.address
            };
            let field = ui.place(
                rect(195., 48. - dy, w - 267., 30.),
                TextEdit::singleline(text)
                    .frame(false)
                    .desired_width(w - 270.)
                    .hint_text("Фильтр по имени, *.pdf, ext:jpg,png")
                    .font(FontId::proportional(14.)),
            );
            if focus.is_some() {
                field.request_focus();
            }
            if search && field.changed() {
                tab.rebuild();
            }
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                if search {
                    tab.filter.query.clear();
                    tab.rebuild();
                }
                self.shell.search = false;
                self.shell.address = false;
                tab.address = tab.path.display().to_string();
            } else if field.lost_focus() && !search {
                if ctx.input(|i| i.key_pressed(Key::Enter)) {
                    tab.navigate(&ctx, PathBuf::from(tab.address.trim().trim_matches('"')));
                    self.shell.tag = None;
                } else {
                    tab.address = tab.path.display().to_string();
                }
                self.shell.address = false;
            }
        } else {
            let mut parts: Vec<_> = tab.path.ancestors().map(Path::to_owned).collect();
            parts.reverse();
            let start = parts.len().saturating_sub(((w - 308.) / 132.) as usize);
            let mut x = 192.;
            for (i, p) in parts.iter().enumerate().skip(start) {
                let label = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                let text = label.trim_end_matches('\\');
                icon(ui, rect(x, 46. - dy, 18., 34.), 0xe76c, MUTED, 10.);
                x += 20.;
                let last = i + 1 == parts.len();
                let width = ui
                    .painter()
                    .layout_no_wrap(text.into(), face(14., last), TEXT)
                    .size()
                    .x
                    .min(if last { 230. } else { 106. })
                    + 10.;
                let area = rect(x, 48. - dy, width, 30.);
                let rr = hit(ui, area);
                if rr.hovered() {
                    fill(ui, area, HOVER, 5);
                }
                line(
                    ui,
                    area.shrink2(vec2(5., 0.)),
                    text,
                    14.,
                    if last { TEXT } else { SUB },
                    last,
                );
                if rr.clicked() {
                    tab.navigate(&ctx, p.clone());
                    self.shell.tag = None;
                }
                x += width;
            }
            if x < w - 67.
                && hit(ui, rect(x, 47. - dy, w - x - 67., 32.))
                    .on_hover_text("Изменить путь   Ctrl+L")
                    .clicked()
            {
                self.shell.address = true;
                self.want_path = true;
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, r: Rect) {
        let ctx = ui.ctx().clone();
        let bottom = r.bottom() - 44.;
        let compact = self.shell.gallery;
        let mut inside = child(
            ui,
            Rect::from_min_max(r.min, pos2(r.right(), bottom)),
            "nav",
        );
        let w = r.width() - 19.;
        let nav_scroll = ScrollArea::vertical()
            .id_salt("pins")
            .auto_shrink([false, false]);
        let pins = |ui: &mut Ui| {
            let x = ui.min_rect().left() + 10.;
            let mut y = ui.min_rect().top() + 4.;
            let tab = self.panes[self.active].tab();
            let group = |ui: &Ui, y: &mut f32, title: &str| {
                *y += if compact { 4. } else { 9. };
                line(ui, rect(x + 7., *y, w, 24.), title, 12., MUTED, false);
                *y += 24.;
            };
            for (i, (title, path, code)) in self.shell.pinned.iter().enumerate() {
                if i == 1 {
                    group(ui, &mut y, "Закреплено");
                }
                let area = rect(x, y, w, if compact { 27. } else { 31. });
                let rr = hit(ui, area);
                let current = path == &tab.path && !self.shell.settings;
                if current || rr.hovered() {
                    fill(ui, area, if current { SEL } else { HOVER }, 13);
                }
                if current {
                    stroke(ui, area, rgb(0x58545e), 13);
                }
                icon(ui, rect(x + 5., y, 23., area.height()), *code, LILAC, 15.);
                line(
                    ui,
                    rect(x + 33., y, w - 37., area.height()),
                    title,
                    14.,
                    TEXT,
                    false,
                );
                if rr.on_hover_text(path.display().to_string()).clicked() {
                    tab.navigate(&ctx, path.clone());
                    self.shell.settings = false;
                    self.shell.tag = None;
                }
                y += if compact { 27. } else { 33. };
            }
            let short = r.height() < 530.;
            if short {
                y += 9.;
                if named(ui, rect(x, y, w, 32.), "Корзина", 0xe74d, false) {
                    files::recycle_folder();
                }
                y += 39.;
            }
            group(ui, &mut y, "Диски");
            for (path, free, total) in &self.shell.space {
                let rr = hit(ui, rect(x, y, w, 42.));
                if rr.hovered() || &tab.path == path {
                    fill(ui, rr.rect, HOVER, 7);
                }
                icon(ui, rect(x + 5., y, 23., 30.), 0xeda2, SUB, 15.);
                let d = path.display().to_string();
                line(
                    ui,
                    rect(x + 33., y, w - 38., 30.),
                    format!("Локальный диск ({})", d.trim_end_matches('\\')),
                    13.,
                    TEXT,
                    false,
                );
                fill(ui, rect(x + 33., y + 31., w - 43., 2.), LINE, 1);
                if *total > 0 {
                    fill(
                        ui,
                        rect(
                            x + 33.,
                            y + 31.,
                            (w - 43.) * (1. - *free as f32 / *total as f32),
                            2.,
                        ),
                        LILAC,
                        1,
                    );
                }
                if rr
                    .on_hover_text(format!(
                        "Свободно {} из {}",
                        format::size(*free),
                        format::size(*total)
                    ))
                    .clicked()
                {
                    tab.navigate(&ctx, path.clone());
                    self.shell.settings = false;
                    self.shell.tag = None;
                }
                y += 43.;
            }
            group(ui, &mut y, "Метки");
            for (id, (name, c)) in TAGS.iter().enumerate() {
                let rr = hit(ui, rect(x, y, w, 28.));
                if rr.hovered() || self.shell.tag == Some(id) {
                    fill(ui, rr.rect, HOVER, 6);
                }
                icon(ui, rect(x + 6., y, 22., 28.), 0xe8ec, *c, 15.);
                line(ui, rect(x + 33., y, w - 36., 28.), name, 13.5, TEXT, false);
                if rr.on_hover_text("Фильтр по метке в текущей папке. Назначить метку можно на панели инструментов.").clicked(){
                    self.shell.tag=if self.shell.tag==Some(id){None}else{Some(id)};self.compare=false;
                    tab.selected.clear();self.shell.settings=false;
                }
                y += 29.;
            }
            y += 5.;
            if !short && named(ui, rect(x, y, w, 32.), "Корзина", 0xe74d, false) {
                files::recycle_folder();
            }
            ui.allocate_space(vec2(w, (y + 38. - ui.min_rect().top()).max(1.)));
        };
        nav_scroll.show(&mut inside, pins);
        fill(ui, rect(r.left() + 10., bottom, w, 1.), LINE, 0);
        if named(
            ui,
            rect(r.left() + 10., bottom + 5., w, 32.),
            "Настройки",
            0xe713,
            self.shell.settings,
        ) {
            self.shell.settings = !self.shell.settings;
        }
    }

    pub(crate) fn keep(&mut self, action: Action) {
        let t = self.panes[self.active].current();
        if t.selected.is_empty() {
            return;
        }
        if t.archive && action != Action::Copy {
            return;
        }
        self.shell.clipboard = Some((action, t.path.clone(), t.names()));
        self.status = format!(
            "Выбрано {}. Откройте папку назначения и нажмите «Вставить».",
            t.selected.len()
        );
        self.failed = false;
    }
    pub(crate) fn paste(&mut self) {
        if self.working.is_some() || self.pending.is_some() {
            return;
        }
        if let Some((action, source, names)) = &self.shell.clipboard {
            let tab = self.panes[self.active].current();
            if tab.archive || !tab.ready() {
                return;
            }
            self.pending = Some(Job {
                action: *action,
                source: source.clone(),
                names: names.clone(),
                target: tab.path.clone(),
                input: String::new(),
            });
            self.first = true;
        }
    }
    fn copy_path(&mut self, ctx: &Context) {
        let n = self.panes[self.active].current().selected.len();
        let tab = self.panes[self.active].current();
        ctx.copy_text(if n == 0 {
            tab.path.display().to_string()
        } else {
            tab.names()
                .iter()
                .map(|name| tab.path.join(name).display().to_string())
                .collect::<Vec<_>>()
                .join("\r\n")
        });
        self.status = "Путь скопирован".into();
        self.failed = false;
    }

    fn themed_menu(
        &mut self,
        ui: &mut Ui,
        pos: Pos2,
        count: usize,
        folder: bool,
    ) -> Option<FileCommand> {
        use FileCommand::*;
        let session = self.shell.session.as_mut()?;
        session.poll();
        let ctx = ui.ctx().clone();
        let mut open = true;
        let mut choice = None;
        let mut invoke = None;
        let mut navigate = None;
        let height = (ctx.screen_rect().height() - 28.).min(557.);
        let width = 369.;
        let anchor = pos
            .min(ctx.screen_rect().max - vec2(width + 22., height + 16.))
            .max(pos2(6., 6.));
        let frame = Frame::popup(ui.style())
            .fill(rgb(0x1b1a1e))
            .stroke(Stroke::new(1_f32, rgb(0x46434b)))
            .corner_radius(10)
            .inner_margin(6);
        Popup::new(Id::new("shell-actions"), ctx.clone(), anchor, ui.layer_id())
            .kind(PopupKind::Menu)
            .open_bool(&mut open)
            .close_behavior(if ctx.input(|i| i.pointer.secondary_clicked()) {
                PopupCloseBehavior::IgnoreClicks
            } else {
                PopupCloseBehavior::CloseOnClickOutside
            })
            .frame(frame)
            .width(width + 12.)
            .show(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                let mut used = 0.;
                let nested = session.page.as_ref().is_some_and(|p| !p.title.is_empty());
                if !nested {
                    let actions = if count > 0 {
                        vec![
                            (Cut, 0xe8c6, "Вырезать в Lite   Ctrl+X", true),
                            (Copy, 0xe8c8, "Копировать в Lite   Ctrl+C", true),
                            (PathText, 0xe72d, "Копировать путь", true),
                            (Rename, 0xe8ac, "Переименовать   F2", count == 1),
                            (Tag, 0xe8ec, "Метка", true),
                            (Info, 0xe946, "Свойства в Lite", count == 1),
                            (Trash, 0xe74d, "В корзину   Del", true),
                        ]
                    } else {
                        vec![
                            (New, 0xe8f4, "Новая папка   F7", true),
                            (
                                Paste,
                                0xe77f,
                                "Вставить из Lite   Ctrl+V",
                                self.shell.clipboard.is_some(),
                            ),
                            (PathText, 0xe72d, "Копировать путь", true),
                            (Refresh, 0xe72c, "Обновить   F5", true),
                            (View, 0xf0e2, "Список / галерея", true),
                            (Hidden, 0xe7b3, "Скрытые файлы", true),
                        ]
                    };
                    let (strip, _) = ui.allocate_exact_size(vec2(width, 42.), Sense::hover());
                    let step = width / actions.len() as f32;
                    for (i, (cmd, glyph, tip, enabled)) in actions.into_iter().enumerate() {
                        let rect = rect(
                            strip.left() + step * i as f32 + 3.,
                            strip.top() + 2.,
                            step - 6.,
                            36.,
                        );
                        let r = hit(ui, rect);
                        if r.hovered() && enabled {
                            fill(ui, rect, rgb(0x353239), 6);
                        }
                        icon(
                            ui,
                            rect,
                            glyph,
                            if !enabled {
                                MUTED
                            } else if cmd == Trash {
                                RED
                            } else {
                                LILAC
                            },
                            17.,
                        );
                        if r.on_hover_text(tip).clicked() && enabled {
                            choice = Some(cmd);
                        }
                    }
                    used += 42.;
                    if folder {
                        if menu_row(ui, width, 0xe8b7, "Открыть здесь", true, false, false)
                        {
                            choice = Some(Open);
                        }
                        if menu_row(
                            ui,
                            width,
                            0xe8f9,
                            "В новой вкладке",
                            self.panes[self.active].tabs.len() < 8,
                            false,
                            false,
                        ) {
                            choice = Some(NewTab);
                        }
                        used += 64.;
                    }
                }
                let (header, _) = ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
                fill(ui, rect(header.left(), header.top(), width, 1.), LINE, 0);
                if let Some(page) = &session.page
                    && nested
                {
                    let back = hit(ui, header);
                    if back.hovered() {
                        fill(ui, header, HOVER, 4);
                    }
                    icon(
                        ui,
                        rect(header.left() + 6., header.top(), 24., 30.),
                        0xe72b,
                        LILAC,
                        14.,
                    );
                    line(
                        ui,
                        rect(header.left() + 36., header.top(), width - 45., 30.),
                        &page.title,
                        13.,
                        TEXT,
                        true,
                    );
                    if back.clicked() && !session.loading {
                        navigate = Some(None);
                    }
                } else {
                    line(
                        ui,
                        rect(header.left() + 10., header.top(), width - 15., 30.),
                        "Команды Windows",
                        12.,
                        MUTED,
                        true,
                    );
                }
                let available = if session.loading && session.page.is_none() {
                    48.
                } else {
                    (height - used - 65.).min(session.page.as_ref().map_or(48., |p| {
                        p.entries
                            .iter()
                            .map(|i| if i.separator { 39. } else { 32. })
                            .sum::<f32>()
                            .max(48.)
                    }))
                };
                let mut rows = child(
                    ui,
                    Rect::from_min_size(ui.next_widget_position(), vec2(width, available)),
                    ("extension-list", session.generation),
                );
                if session.loading {
                    rows.horizontal(|ui| {
                        ui.add_space(10.);
                        ui.add(Spinner::new().size(15.).color(LILAC));
                        ui.add_space(9.);
                        ui.label(RichText::new("Загрузка команд программ…").color(SUB));
                    });
                } else if let Some(page) = &session.page
                    && !page.entries.is_empty()
                {
                    ScrollArea::vertical()
                        .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysVisible)
                        .auto_shrink([false, false])
                        .show(&mut rows, |ui| {
                            for (i, item) in page.entries.iter().enumerate() {
                                if item.separator {
                                    let (sep, _) =
                                        ui.allocate_exact_size(vec2(width, 7.), Sense::hover());
                                    fill(
                                        ui,
                                        rect(sep.left() + 4., sep.top() + 3., width - 12., 1.),
                                        LINE,
                                        0,
                                    );
                                }
                                let glyph = menu_glyph(&item.label, item.nested);
                                if menu_row(
                                    ui,
                                    width - 7.,
                                    glyph,
                                    &item.label,
                                    item.enabled,
                                    item.nested,
                                    item.checked,
                                ) {
                                    if item.nested {
                                        navigate = Some(Some(i))
                                    } else {
                                        invoke = Some(i)
                                    }
                                }
                            }
                        });
                } else {
                    rows.label(RichText::new("Используйте классическое меню Windows.").color(SUB));
                }
                ui.allocate_space(vec2(width, available));
                let (footer, resp) = ui.allocate_exact_size(vec2(width, 35.), Sense::click());
                fill(ui, rect(footer.left(), footer.top(), width, 1.), LINE, 0);
                if resp.hovered() {
                    fill(ui, footer, HOVER, 6);
                }
                icon(
                    ui,
                    rect(footer.left() + 6., footer.top(), 24., 35.),
                    0xe712,
                    LILAC,
                    16.,
                );
                line(
                    ui,
                    rect(footer.left() + 36., footer.top(), 220., 35.),
                    "Классическое меню Windows",
                    13.5,
                    TEXT,
                    false,
                );
                ui.painter().text(
                    footer.right_center() - vec2(9., 0.),
                    Align2::RIGHT_CENTER,
                    "Shift + ПКМ",
                    face(12., false),
                    MUTED,
                );
                if resp.clicked() {
                    self.shell.native_request = Some((pos, true));
                }
            });
        if let Some(target) = navigate {
            session.browse(target);
        }
        if let Some(i) = invoke {
            let t = self.panes[self.active].current();
            self.shell.running = Some((session.invoke(i), t.path.clone(), t.names()));
            self.status = "Выполняется команда Windows…".into();
            self.failed = false;
        }
        if !open || choice.is_some() || invoke.is_some() || self.shell.native_request.is_some() {
            self.shell.menu = None;
            self.shell.session = None;
        }
        choice
    }
    fn file_menu(&mut self, ui: &mut Ui) {
        let Some(pos) = self.shell.menu else { return };
        if self.pending.is_some()
            || self.shell.show_tags
            || self.shell.settings
            || self.working.is_some()
        {
            self.shell.menu = None;
            self.shell.session = None;
            return;
        }
        let ctx = ui.ctx().clone();
        let tab = self.panes[self.active].current();
        let count = tab.selected.len();
        let folder = count == 1 && {
            let e = &tab.all[*tab.selected.first().unwrap()];
            e.is_dir() || (!tab.archive && e.ext.as_ref() == "zip")
        };
        use FileCommand::*;
        let choice = if self.shell.session.is_some() {
            self.themed_menu(ui, pos, count, folder)
        } else {
            let mut open = true;
            let mut choice = None;

            let frame = Frame::popup(ui.style())
                .fill(rgb(0x1d1c20))
                .stroke(Stroke::new(1_f32, rgb(0x414044)))
                .corner_radius(9)
                .inner_margin(5);
            Popup::new(
                Id::new(("file-actions", count > 0, folder)),
                ctx.clone(),
                pos,
                ui.layer_id(),
            )
            .kind(PopupKind::Menu)
            .close_behavior(
                if ctx.input(|i| i.pointer.secondary_clicked())
                    && ctx.pointer_interact_pos() == Some(pos)
                {
                    PopupCloseBehavior::IgnoreClicks
                } else {
                    PopupCloseBehavior::CloseOnClick
                },
            )
            .open_bool(&mut open)
            .frame(frame)
            .width(249.)
            .show(|ui| {
                ui.set_width(239.);
                ui.spacing_mut().item_spacing = vec2(0., 1.);
                let mut row =
                    |ui: &mut Ui, cmd: FileCommand, code, text: &str, key: &str, enabled: bool| {
                        let (r, resp) = ui.allocate_exact_size(vec2(239., 31.), Sense::click());
                        if resp.hovered() && enabled {
                            fill(ui, r, rgb(0x343238), 5);
                        }
                        let tint = if !enabled {
                            rgb(0x79777d)
                        } else if cmd == Trash {
                            RED
                        } else {
                            TEXT
                        };
                        icon(
                            ui,
                            rect(r.left() + 6., r.top(), 24., 31.),
                            code,
                            if tint == TEXT { LILAC } else { tint },
                            15.,
                        );
                        line(
                            ui,
                            rect(
                                r.left() + 36.,
                                r.top(),
                                if key.is_empty() { 197. } else { 145. },
                                31.,
                            ),
                            text,
                            14.,
                            tint,
                            false,
                        );
                        ui.painter().text(
                            r.right_center() - vec2(10., 0.),
                            Align2::RIGHT_CENTER,
                            key,
                            face(12., false),
                            MUTED,
                        );
                        if enabled && resp.clicked() {
                            choice = Some(cmd);
                        }
                    };
                if count > 0 {
                    row(ui, Open, 0xe8e5, "Открыть", "", count == 1);
                    if folder {
                        row(
                            ui,
                            NewTab,
                            0xe8f9,
                            "В новой вкладке",
                            "",
                            self.panes[self.active].tabs.len() < 8,
                        );
                    }
                    ui.separator();
                    row(ui, Cut, 0xe8c6, "Вырезать", "Ctrl+X", !tab.archive);
                    row(ui, Copy, 0xe8c8, "Копировать", "Ctrl+C", true);
                    row(ui, PathText, 0xe72d, "Копировать путь", "", true);
                    row(
                        ui,
                        Rename,
                        0xe8ac,
                        "Переименовать",
                        "F2",
                        !tab.archive && count == 1,
                    );
                    row(ui, Tag, 0xe8ec, "Назначить метку", "", true);
                    ui.separator();
                    row(ui, Info, 0xe946, "Свойства", "", count == 1);
                    row(ui, Trash, 0xe74d, "В корзину", "Del", !tab.archive);
                } else {
                    row(
                        ui,
                        New,
                        0xe8f4,
                        "Новая папка",
                        "F7",
                        !tab.archive && tab.ready(),
                    );
                    row(
                        ui,
                        Paste,
                        0xe77f,
                        "Вставить",
                        "Ctrl+V",
                        !tab.archive && tab.ready() && self.shell.clipboard.is_some(),
                    );
                    row(ui, PathText, 0xe72d, "Копировать путь", "", true);
                    ui.separator();
                    row(ui, Refresh, 0xe72c, "Обновить", "F5", true);
                    row(
                        ui,
                        View,
                        0xf0e2,
                        if self.shell.gallery {
                            "Показать списком"
                        } else {
                            "Показать галерею"
                        },
                        "",
                        true,
                    );
                    row(
                        ui,
                        Hidden,
                        0xe7b3,
                        if self.hidden {
                            "Скрыть скрытые файлы"
                        } else {
                            "Показать скрытые"
                        },
                        "",
                        true,
                    );
                }
            });
            if !open || choice.is_some() {
                self.shell.menu = None;
            }
            choice
        };
        let tab = self.panes[self.active].current();
        let Some(cmd) = choice else { return };
        match cmd {
            Open | NewTab => {
                let idx = *tab.selected.first().unwrap();
                let path = tab.path.join(tab.all[idx].name.as_ref());
                if folder {
                    let pane = &mut self.panes[self.active];
                    if cmd == NewTab {
                        pane.add(&ctx);
                    }
                    pane.tab().navigate(&ctx, path);
                    self.shell.tag = None;
                    self.status.clear();
                } else if tab.archive {
                    self.shell.open_archive_file(&ctx, path);
                    self.status = "Чтение ZIP…".into();
                    self.failed = false;
                } else if let Err(e) = files::open_document(&path) {
                    self.failed = true;
                    self.status = e.to_string();
                }
            }
            Cut => self.keep(Action::Move),
            Copy => self.keep(Action::Copy),
            PathText => self.copy_path(&ctx),
            Rename => self.ask(Action::Rename),
            Tag => self.shell.show_tags = true,
            Info => {
                self.shell.details = true;
                if ui.max_rect().width() < 1200. {
                    self.shell.split = false;
                    self.compare = false;
                }
            }
            Trash => self.ask(Action::Recycle),
            New => self.ask(Action::New),
            Paste => self.paste(),
            Refresh => self.refresh(&ctx),
            View => {
                self.shell.gallery = !self.shell.gallery;
                self.panes[self.active].tab().reset_scroll = true;
            }
            Hidden => self.hidden = !self.hidden,
        }
    }

    fn tools(&mut self, ui: &mut Ui, r: Rect) {
        let ctx = ui.ctx().clone();
        fill(ui, r, rgb(0x111113), 6);
        let y = r.center().y - 15.;
        let mut x = r.left() + 8.;
        if named(ui, rect(x, y, 95., 30.), "Создать", 0xe948, false) {
            self.ask(Action::New);
        }
        x += 103.;
        fill(ui, rect(x, y + 5., 1., 20.), LINE, 0);
        x += 8.;
        let tab = self.panes[self.active].current();
        let n = tab.selected.len();
        let free = self.working.is_none();
        let buttons = [
            (0xe8c6, "Вырезать   Ctrl+X", !tab.archive && n > 0),
            (0xe8c8, "Копировать   Ctrl+C", n > 0),
            (
                0xe77f,
                "Вставить   Ctrl+V",
                !tab.archive && self.shell.clipboard.is_some(),
            ),
            (0xe8ac, "Переименовать   F2", !tab.archive && n == 1),
            (0xe72d, "Копировать путь", true),
            (0xe74d, "В корзину   Del", !tab.archive && n > 0),
            (0xe8ec, "Назначить метку", n > 0),
            (0xe90f, "Настройки и тест скорости", true),
        ];
        for (i, (id, title, enabled)) in buttons.into_iter().enumerate() {
            if tool(ui, rect(x, y, 31., 30.), id, title, false, enabled && free) {
                match i {
                    0 => self.keep(Action::Move),
                    1 => self.keep(Action::Copy),
                    2 => self.paste(),
                    3 => self.ask(Action::Rename),
                    4 => self.copy_path(&ctx),
                    5 => self.ask(Action::Recycle),
                    6 => self.shell.show_tags = true,
                    _ => self.shell.settings = true,
                }
            }
            x += 34.;
        }
        let right = r.right() - 8.;
        for (i, (id, title, on)) in [
            (0xe8a0, "Свойства и предпросмотр", self.shell.details),
            (
                if self.shell.gallery { 0xea37 } else { 0xf0e2 },
                "Список / галерея",
                self.shell.gallery,
            ),
            (0xe8cb, "Изменить направление сортировки", false),
            (0xe71c, "Фильтр по имени", self.shell.search),
            (0xe7c4, "Две панели", self.shell.split),
            (0xe9e9, "Сравнить содержимое панелей", self.compare),
        ]
        .into_iter()
        .enumerate()
        {
            if tool(
                ui,
                rect(right - 32. - i as f32 * 36., y, 32., 30.),
                id,
                title,
                on,
                true,
            ) {
                let t = self.panes[self.active].tab();
                match i {
                    0 => self.shell.details = !self.shell.details,
                    1 => {
                        self.shell.gallery = !self.shell.gallery;
                        t.reset_scroll = true;
                    }
                    2 => {
                        t.sort.dir = t.sort.dir.flip();
                        t.rebuild();
                    }
                    3 => {
                        self.shell.search = !self.shell.search;
                        if !self.shell.search {
                            t.filter.query.clear();
                            t.rebuild();
                        }
                    }
                    4 => {
                        self.shell.split = !self.shell.split;
                        if !self.shell.split {
                            self.compare = false;
                        }
                    }
                    _ => {
                        self.compare = !self.compare;
                        if self.compare {
                            self.shell.split = true;
                            self.shell.gallery = false;
                            self.shell.details = false;
                            self.shell.tag = None;
                        }
                    }
                }
            }
        }
        fill(ui, rect(r.left(), r.bottom() - 1., r.width(), 1.), LINE, 0);
    }

    fn details(&mut self, ui: &mut Ui, r: Rect) {
        fill(ui, rect(r.left(), r.top(), 1., r.height()), LINE, 0);
        let ctx = ui.ctx().clone();
        let t = self.panes[self.active].current();
        let Some(&idx) = t.selected.first() else {
            icon(
                ui,
                rect(r.left(), r.top() + 72., r.width(), 48.),
                0xe8a1,
                MUTED,
                32.,
            );
            line(
                ui,
                rect(r.left() + 28., r.top() + 124., r.width() - 37., 30.),
                "Выберите файл",
                14.,
                SUB,
                false,
            );
            return;
        };
        let e = &t.all[idx];
        let path = t.path.join(e.name.as_ref());
        let mut body = child(ui, r.shrink(11.), "props");
        ScrollArea::vertical().show(&mut body, |ui| {
            let x = ui.min_rect().left();
            let mut y = ui.min_rect().top();
            let w = r.width() - 24.;
            let area = rect(x, y, w, w * 0.83);
            fill(ui, area, rgb(0x1e1e20), 6);
            let mut info = None;
            if !t.archive
                && let Some(photo) = self.shell.cache.get(&ctx, &t.path, e)
            {
                thumb(ui, area, photo);
                info = Some(photo.info.clone());
            } else {
                file_icon(ui, area, e, true);
            }
            y += area.height() + 7.;
            line(ui, rect(x, y, w, 30.), &e.name, 14., TEXT, true);
            y += 36.;
            fill(ui, rect(x, y, w, 1.), LINE, 0);
            y += 10.;
            for (key, value) in [
                ("Тип", Some(kind(e))),
                (
                    "Размер",
                    if e.is_dir() {
                        self.shell.values.get(&path).cloned()
                    } else {
                        Some(format::size(e.size))
                    },
                ),
                (
                    "Размеры",
                    info.as_deref()
                        .and_then(|v| v.split_once(" · "))
                        .map(|(dims, _)| dims.into()),
                ),
                (
                    "Глубина",
                    info.as_deref()
                        .and_then(|v| v.split_once(" · "))
                        .map(|(_, bits)| bits.into()),
                ),
                (
                    "Изменён",
                    (!t.archive).then(|| format::datetime_full(e.modified_ms)),
                ),
                (
                    "Создан",
                    (!t.archive).then(|| format::datetime_full(e.created_ms)),
                ),
                ("Папка", Some(t.path.display().to_string())),
            ] {
                let Some(value) = value else { continue };
                line(ui, rect(x, y, 65., 23.), key, 12., MUTED, false);
                let a = rect(x + 68., y, w - 68., 23.);
                line(ui, a, &value, 12., TEXT, false);
                hit(ui, a).on_hover_text(value);
                y += 24.;
            }
            y += 10.;
            if !t.archive && !e.is_symlink() && self.shell.calc.is_none() {
                let text = if e.is_dir() {
                    "Размер папки"
                } else {
                    "Вычислить SHA-256"
                };
                if ui
                    .place(
                        rect(x, y, w, 33.),
                        Button::new(RichText::new(text).color(TEXT))
                            .fill(rgb(0x212123))
                            .min_size(vec2(w, 33.)),
                    )
                    .clicked()
                {
                    let p = path.clone();
                    let dir = e.is_dir();
                    self.shell.calc = Some((
                        path.clone(),
                        model::run(&ctx, move || {
                            if dir {
                                media::folder_size(&p)
                            } else {
                                media::hash(&p)
                            }
                        }),
                    ));
                }
            } else if self.shell.calc.is_some() {
                line(ui, rect(x, y, w, 32.), "Вычисление…", 13., SUB, false);
            }
            y += 44.;
            if !e.is_dir()
                && let Some(s) = self.shell.values.get(&path)
            {
                for text in s.as_bytes().chunks(24) {
                    line(
                        ui,
                        rect(x, y, w, 18.),
                        String::from_utf8_lossy(text),
                        12.,
                        SUB,
                        false,
                    );
                    y += 18.;
                }
                if named(ui, rect(x, y, w, 30.), "Копировать хеш", 0xe8c8, false) {
                    ctx.copy_text(s.clone());
                }
                y += 40.;
            }
            ui.allocate_space(vec2(w, y - ui.min_rect().top()));
        });
    }

    fn preferences(&mut self, ui: &mut Ui, r: Rect) {
        let mut area = child(
            ui,
            r.shrink2(vec2((r.width() * 0.044).round(), 23.)),
            "settings",
        );
        let prefs = |ui: &mut Ui| {
            ui.visuals_mut().override_text_color = Some(TEXT);
            ui.spacing_mut().item_spacing = vec2(14., 10.);
            let orange = rgb(0xff7738);
            let gray = rgb(0x51515e);
            let running = self.shell.bench.is_some();
            let ready = !self.shell.results.is_empty();
            ui.horizontal(|ui| {
                ui.heading(RichText::new("Тест скорости").size(21.).strong());
                let label = if running {
                    "Измеряем…"
                } else if ready {
                    "Повторить"
                } else {
                    "Запустить два замера"
                };
                if ui
                    .add_enabled(!running, Button::new(label).fill(rgb(0x393942)))
                    .clicked()
                {
                    let previous = self.shell.results.first().copied();
                    self.shell.bench = Some(model::run(ui.ctx(), move || {
                        let baseline = match previous {
                            Some(t) => t,
                            None => media::benchmark()?,
                        };
                        Ok([media::benchmark()?, baseline])
                    }));
                }
            });
            ui.label(RichText::new("Два последовательных запуска RustyFiles Lite во временной папке. Чем меньше время, тем лучше.").color(SUB));
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 390.), Sense::hover());
            let x = r.left();
            let w = r.width();
            let label_width = (w * 0.306).max(204.);
            let chart = x + label_width;
            let col = r.right() - 88.;
            for (x0, title) in [(x, "Тест"), (chart, "Время"), (col, "Ускорение")]
            {
                line(ui, rect(x0, r.top(), 120., 34.), title, 14., MUTED, false);
            }
            for (i, (title, sub)) in [
                ("Открытие папки", "1 000 файлов"),
                ("Сортировка", "1 000 имён"),
                ("Миниатюры", "20 кадров PNG, 800 × 450"),
                ("Копирование", "100 файлов по 1 КБ"),
            ]
            .iter()
            .enumerate()
            {
                let y = r.top() + 34. + i as f32 * 82.;
                fill(ui, rect(x, y, w, 1.), rgb(0x35353c), 0);
                line(
                    ui,
                    rect(x, y + 14., label_width - 10., 26.),
                    title,
                    18.,
                    TEXT,
                    true,
                );
                line(
                    ui,
                    rect(x, y + 42., label_width - 10., 23.),
                    sub,
                    14.,
                    SUB,
                    false,
                );
                if let [now, prev] = self.shell.results.as_slice() {
                    let peak = now[i].max(prev[i]).max(0.0001);
                    for (j, a) in [now, prev].into_iter().enumerate() {
                        let width = ((col - chart - 129.) * (a[i] / peak) as f32).max(4.);
                        let yy = y + 22. + j as f32 * 25.;
                        fill(
                            ui,
                            rect(chart, yy, width, 11.),
                            if j == 0 { orange } else { gray },
                            6,
                        );
                        line(
                            ui,
                            rect(chart + width + 10., yy - 7., 114., 25.),
                            format!("{:.2} мс", a[i]),
                            14.,
                            if j == 0 { TEXT } else { SUB },
                            false,
                        );
                    }
                    if now[i] > 0. {
                        line(
                            ui,
                            rect(col, y, 88., 82.),
                            format!("{:.2}×", prev[i] / now[i]),
                            24.,
                            orange,
                            true,
                        );
                    }
                } else {
                    line(
                        ui,
                        rect(chart, y, col - chart, 82.),
                        if running {
                            "Идёт замер…"
                        } else {
                            "Нет замеров"
                        },
                        14.,
                        MUTED,
                        false,
                    );
                }
            }
            fill(ui, rect(x, r.bottom() - 28., w, 1.), rgb(0x35353c), 0);
            let (legend, _) = ui.allocate_exact_size(vec2(w, 24.), Sense::hover());
            for (dx, c, title) in [
                (0., orange, "Текущий замер"),
                (175., gray, "Предыдущий замер"),
            ] {
                fill(ui, rect(x + dx, legend.center().y - 4., 21., 9.), c, 5);
                line(
                    ui,
                    rect(x + dx + 29., legend.top(), 145., 24.),
                    title,
                    14.,
                    SUB,
                    false,
                );
            }
            line(
                ui,
                rect(legend.right() - 251., legend.top(), 251., 24.),
                concat!(
                    "RustyFiles Lite ",
                    env!("CARGO_PKG_VERSION"),
                    "   /   Windows x64"
                ),
                14.,
                SUB,
                false,
            );
            ui.add_space(11.);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.hidden, "Показывать скрытые файлы");
                ui.checkbox(&mut self.shell.auto_gallery, "Галерея для папок с фото");
                ui.add(Slider::new(&mut self.shell.tile, 125.0..=255.).text("Размер плитки"));
            });
            ui.add_enabled(
                self.shell.native_available,
                Checkbox::new(
                    &mut self.shell.windows_menu,
                    "Контекстное меню Windows с расширениями программ",
                ),
            );
            ui.add_enabled(
                self.shell.windows_menu,
                Checkbox::new(
                    &mut self.shell.preload,
                    "Готовить команды Windows при наведении",
                ),
            );
            ui.checkbox(
                &mut self.shell.native_dark,
                "Нативное тёмное меню со всеми командами Windows",
            );
            ui.checkbox(
                &mut self.shell.hover_preview,
                "Предпросмотр фото и видео при наведении",
            );
            ui.label(RichText::new("Shift + ПКМ открывает классическое меню Windows. Alt + ПКМ открывает меню Lite без расширений.").color(SUB));
            if self.failed {
                ui.colored_label(RED, &self.status);
            }
        };
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut area, prefs);
    }

    pub fn draw(&mut self, ctx: &Context) {
        if let Some((name, task)) = &self.shell.preview
            && let Ok(result) = task.try_recv()
        {
            self.status.clear();
            match result {
                Ok(doc) => self.shell.document = Some((name.clone(), doc)),
                Err(e) => {
                    self.failed = true;
                    self.status = e;
                }
            }
            self.shell.preview = None;
        }
        self.shell.hovered = false;
        self.shell.hover_target = None;
        self.shell.drop_folder = None;
        self.poll(ctx);
        self.shell.cache.poll(ctx);
        if let Some((path, rx)) = &self.shell.calc
            && let Ok(result) = rx.try_recv()
        {
            match result {
                Ok(value) => {
                    self.shell.values.insert(path.clone(), value);
                }
                Err(e) => {
                    self.status = e;
                    self.failed = true;
                }
            }
            self.shell.calc = None;
        }
        if let Some(rx) = &self.shell.bench
            && let Ok(result) = rx.try_recv()
        {
            match result {
                Ok(t) => {
                    self.shell.results = t.to_vec();
                    self.failed = false;
                }
                Err(e) => {
                    self.failed = true;
                    self.status = e;
                }
            }
            self.shell.bench = None;
        }
        if let Some(tag) = self.shell.tag {
            for pane in &mut self.panes {
                let t = pane.tab();
                t.selected.retain(|&i| {
                    self.shell.tags.get(&t.path.join(t.all[i].name.as_ref())) == Some(&tag)
                });
            }
        }
        if self.shell.settings && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.shell.settings = false;
        }
        let tab = self.panes[self.active].current();
        if self.shell.seen.as_ref() != Some(&tab.path) && tab.ready() {
            self.shell.seen = Some(tab.path.clone());
            self.shell.tag = None;
            if self.shell.auto_gallery && !self.shell.split && !tab.archive {
                let pictures = tab
                    .rows
                    .iter()
                    .filter(|&&i| media::supported(&tab.all[i]))
                    .count();
                self.shell.gallery = pictures > 0 && pictures * 2 >= tab.rows.len();
                self.shell.details = self.shell.gallery;
            }
        }
        let focus = if std::mem::take(&mut self.want_path) {
            Some("path")
        } else if self.shell.document.is_some()
            || self.shell.show_tags
            || self.shell.settings
            || self.shell.menu.is_some()
        {
            None
        } else {
            self.keys(ctx)
        };
        if !ctx.wants_keyboard_input()
            && self.shell.running.is_none()
            && self.shell.waiting.is_none()
            && self.shell.document.is_none()
            && self.pending.is_none()
            && self.working.is_none()
            && !self.shell.settings
            && !self.shell.show_tags
            && self.shell.menu.is_none()
        {
            for event in ctx.input(|i| i.events.clone()) {
                match event {
                    Event::Copy => self.keep(Action::Copy),
                    Event::Cut => self.keep(Action::Move),
                    Event::Paste(_) => self.paste(),
                    _ => {}
                }
            }
        }
        CentralPanel::default()
            .frame(Frame::new().fill(BG))
            .show(ctx, |ui| {
                let bounds = ui.max_rect();
                let (w, h) = (bounds.width(), bounds.height());
                let left = if self.shell.collapsed || self.shell.settings {
                    8.
                } else if self.shell.gallery {
                    178.
                } else {
                    (w * 0.184).clamp(192., 232.)
                };
                let compact = self.shell.gallery && !self.shell.settings;
                let top = if compact { 77. } else { 87. };
                let bar = if compact { 35. } else { 43. };
                let content_top = top + bar;
                let right = w - 9.;
                let bottom = h - 9.;
                self.chrome(ui, w, focus);
                if !self.shell.collapsed && !self.shell.settings {
                    self.sidebar(ui, rect(0., top, left, bottom - top));
                }
                let main = rect(left, top, right - left, bottom - top);
                surface(ui, main, self.shell.settings);
                if self.shell.settings {
                    self.preferences(ui, main);
                } else {
                    self.tools(ui, rect(left, top, right - left, bar));
                    let details = if self.shell.details && (!self.shell.split || w >= 1200.) {
                        (w * 0.148).clamp(209., 248.)
                    } else {
                        0.
                    };
                    if details > 0. {
                        self.details(
                            ui,
                            rect(
                                right - details,
                                content_top,
                                details,
                                bottom - content_top - 30.,
                            ),
                        );
                    }
                    let count = if self.shell.split { 2 } else { 1 };
                    let pw = (right - left - details) / count as f32;
                    let start = self.active;
                    for i in 0..count {
                        let n = if count == 1 { start } else { i };
                        let area = rect(
                            left + i as f32 * pw,
                            content_top,
                            pw,
                            bottom - content_top - 30.,
                        );
                        let marks = self
                            .stats
                            .as_ref()
                            .map(|(_, m)| if n == 0 { &m.left } else { &m.right });
                        let tab = self.panes[n].tab();
                        let mut content = area;
                        if count == 2 {
                            fill(
                                ui,
                                rect(area.left(), area.top(), pw, 28.),
                                if n == self.active { SEL } else { SURFACE },
                                0,
                            );
                            line(
                                ui,
                                rect(area.left() + 10., area.top(), pw - 18., 28.),
                                tab.path.display(),
                                12.,
                                if n == self.active { LILAC } else { SUB },
                                false,
                            );
                            fill(
                                ui,
                                rect(area.left(), area.top(), 1., area.height()),
                                LINE,
                                0,
                            );
                            content.min.y += 28.;
                        }
                        if ui.rect_contains_pointer(area)
                            && ctx.input(|s| {
                                s.pointer.any_pressed()
                                    && s.pointer.interact_pos().is_some_and(|p| area.contains(p))
                            })
                        {
                            self.active = n;
                        }
                        let drop_here = self.shell.drop_point.is_some_and(|p| content.contains(p));
                        if drop_here && tab.ready() && !tab.archive {
                            self.shell.drop_folder = Some(tab.path.clone());
                            stroke(ui, content, LILAC, 5);
                        }
                        let mut body = child(ui, content, ("body", n, self.panes[n].index));
                        let tab = self.panes[n].tab();
                        if let Some(i) = listing(&mut body, content, tab, &mut self.shell, marks) {
                            let path = tab.path.join(tab.all[i].name.as_ref());
                            if tab.all[i].is_dir() || (!tab.archive && crate::archive::zip(&path)) {
                                tab.navigate(ctx, path);
                                self.status.clear();
                                self.shell.tag = None;
                            } else if tab.archive {
                                self.shell.open_archive_file(ctx, path);
                                self.status = "Чтение ZIP…".into();
                                self.failed = false;
                            } else if let Err(e) = files::open_document(&path) {
                                self.failed = true;
                                self.status = e.to_string();
                            }
                        }
                    }
                    fill(ui, rect(left, bottom - 30., right - left, 1.), LINE, 0);
                    let t = self.panes[self.active].current();
                    let bytes = t
                        .selected
                        .iter()
                        .map(|&i| t.all[i].size)
                        .fold(0u64, u64::saturating_add);
                    let n = if let Some(tag) = self.shell.tag {
                        t.rows
                            .iter()
                            .filter(|&&i| {
                                self.shell.tags.get(&t.path.join(t.all[i].name.as_ref()))
                                    == Some(&tag)
                            })
                            .count()
                    } else {
                        t.rows.len()
                    };
                    let summary = if t.selected.is_empty() {
                        format!("Объектов  {n}")
                    } else {
                        format!(
                            "Объектов  {n}     Выбрано  {}  ·  {}",
                            t.selected.len(),
                            format::size(bytes)
                        )
                    };
                    line(
                        ui,
                        rect(left + 12., bottom - 30., 295., 29.),
                        summary,
                        12.,
                        SUB,
                        false,
                    );
                    let status = if self.shell.tag.is_some() {
                        "Фильтр по метке. Нажмите метку ещё раз для сброса."
                    } else if t.archive && self.status.is_empty() {
                        "ZIP · Только чтение · Ctrl+C для извлечения"
                    } else {
                        &self.status
                    };
                    let a = rect(left + 314., bottom - 30., right - left - 324., 29.);
                    line(
                        ui,
                        a,
                        status,
                        12.,
                        if self.failed { RED } else { SUB },
                        false,
                    );
                    if !status.is_empty() {
                        hit(ui, a).on_hover_text(status);
                    }
                }
                stroke(ui, main, LINE, 7);
                stroke(ui, bounds, rgb(0x39383e), 7);
                window_edges(ctx, bounds);
                if self.pending.is_some() || self.shell.show_tags || self.working.is_some() {
                    self.shell.native_request = None;
                } else if let Some((pos, false)) = self.shell.native_request
                    && !self.shell.native_dark
                    && self.shell.prepared.is_some()
                    && let Some(session) = crate::native_menu::Preparation::open(
                        &mut self.shell.prepared,
                        &crate::native_menu::Target::selected(self.panes[self.active].current()),
                        ctx.input(|i| i.time),
                    )
                {
                    // Render an already prepared menu in the release frame.
                    self.shell.native_request = None;
                    self.shell.menu = Some(pos);
                    self.shell.session = Some(session);
                }
                if !self.shell.hovered {
                    self.shell.hover_since = None;
                }
                self.file_menu(ui);
            });
        if self.pending.is_none()
            && self.working.is_none()
            && !self.shell.show_tags
            && !self.shell.settings
            && let Some(target) = self.shell.drop_folder.take()
        {
            let paths = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path.clone())
                    .collect::<Option<Vec<_>>>()
            });
            if let Some(paths) = paths
                && !paths.is_empty()
            {
                match files::drop_job(&paths, target) {
                    Ok(job) => {
                        self.pending = Some(job);
                        self.first = true;
                    }
                    Err(e) => {
                        self.status = e.to_string();
                        self.failed = true;
                    }
                }
            }
        }
        if self.shell.show_tags {
            let mut selected = None;
            let response = Modal::new(Id::new("tags")).show(ctx, |ui| {
                ui.set_width(258.);
                ui.heading("Метка на время сеанса");
                for (i, (s, c)) in TAGS.iter().enumerate() {
                    if ui.button(RichText::new(*s).color(*c)).clicked() {
                        selected = Some(i);
                    }
                }
                if ui.button("Снять метку").clicked() {
                    selected = Some(TAGS.len());
                }
            });
            if let Some(i) = selected {
                let tab = self.panes[self.active].current();
                for n in tab.names() {
                    let p = tab.path.join(n);
                    if i < TAGS.len() {
                        self.shell.tags.insert(p, i);
                    } else {
                        self.shell.tags.remove(&p);
                    }
                }
                self.shell.show_tags = false;
                self.shell.tag = None;
            }
            if response.should_close() {
                self.shell.show_tags = false;
            }
        }
        if let Some((name, doc)) = &self.shell.document {
            let mut close = false;
            let response = Modal::new(Id::new("zip-preview")).show(ctx, |ui| {
                ui.set_width(580.);
                ui.strong(name);
                ui.separator();
                ScrollArea::both()
                    .max_height((ctx.screen_rect().height() - 190.).max(200.))
                    .show(ui, |ui| match doc {
                        crate::archive::Preview::Text(value) => {
                            ui.monospace(value);
                        }
                        crate::archive::Preview::Image(texture) => {
                            ui.image(texture);
                        }
                    });
                close = ui.button("Закрыть").clicked();
            });
            if close || response.should_close() {
                self.shell.document = None;
            }
        }
        self.dialog(ctx);
    }
}

fn listing(
    ui: &mut Ui,
    r: Rect,
    t: &mut Tab,
    s: &mut Shell,
    marks: Option<&Marks>,
) -> Option<usize> {
    let ctx = ui.ctx().clone();
    let gallery = s.gallery;
    let w = r.width() - if gallery { 38. } else { 10. };
    let columns = if gallery {
        ((w / s.tile).floor() as usize).max(1)
    } else {
        1
    };
    let width = w / columns as f32;
    let rh = if gallery {
        (width * 1.13).clamp(152., 232.)
    } else {
        30.
    };
    let size = if w > 360. { 94. } else { 0. };
    let ty = if w > 650. { 130. } else { 0. };
    let date = if w > 470. { 137. } else { 0. };
    let name = w - size - ty - date;
    let mut files = r;
    if gallery {
        files.min.x += 4.;
    }
    if !gallery {
        let mut x = r.left();
        for (k, text, col) in [
            (SortKey::Name, "Имя", name),
            (SortKey::Modified, "Дата изменения", date),
            (SortKey::Type, "Тип", ty),
            (SortKey::Size, "Размер", size),
        ] {
            if col <= 0. {
                continue;
            }
            let a = rect(x, r.top(), col, 31.);
            let rr = hit(ui, a);
            if rr.hovered() {
                fill(ui, a, HOVER, 3);
            }
            line(
                ui,
                rect(x + 15., r.top(), col - 20., 31.),
                text,
                12.,
                SUB,
                true,
            );
            if t.sort.key == k {
                icon(
                    ui,
                    rect(
                        x + if k == SortKey::Name { 46. } else { col - 20. },
                        r.top(),
                        15.,
                        31.,
                    ),
                    if t.sort.dir == SortDir::Asc {
                        0xe70e
                    } else {
                        0xe70d
                    },
                    TEXT,
                    10.,
                );
            }
            if rr.clicked() {
                t.sort = t.sort.toggled(k);
                t.rebuild();
            }
            x += col;
        }
        fill(ui, rect(r.left(), r.top() + 31., r.width(), 1.), LINE, 0);
        files.min.y += 34.;
    }
    let predict = !t.archive
        && s.preload
        && s.windows_menu
        && s.menu.is_none()
        && t.ready()
        && ui.rect_contains_pointer(files)
        && ctx.input(|i| {
            i.focused
                && !i.modifiers.alt
                && !i.modifiers.shift
                && !i.pointer.primary_down()
                && i.smooth_scroll_delta == Vec2::ZERO
        });
    let hover_pos = if predict {
        ctx.pointer_hover_pos()
    } else {
        None
    };
    if predict {
        s.hover_target = crate::native_menu::Target::hovered(t, None);
    }
    let menu_point =
        if ui.rect_contains_pointer(files) && ctx.input(|i| i.pointer.secondary_clicked()) {
            ctx.pointer_interact_pos()
        } else {
            None
        };
    if let Some(pos) = menu_point {
        let keys = ctx.input(|i| i.modifiers);
        s.session = None;
        if !t.archive && s.windows_menu && !keys.alt && t.ready() && s.running.is_none() {
            s.menu = None;
            s.native_request = Some((pos, keys.shift));
        } else {
            s.menu = Some(pos);
        }
    }
    let mut on_entry = false;
    let ids: Vec<usize> = if let Some(tag) = s.tag {
        t.rows
            .iter()
            .enumerate()
            .filter(|&(_, &i)| s.tags.get(&t.path.join(t.all[i].name.as_ref())) == Some(&tag))
            .map(|(i, _)| i)
            .collect()
    } else {
        vec![]
    };
    let total = if s.tag.is_some() {
        ids.len()
    } else {
        t.rows.len()
    };
    if total == 0 {
        if menu_point.is_some() {
            t.selected.clear();
        }
        let text = if t.loading() {
            "Чтение папки…"
        } else if let Some(err) = t.error.as_deref() {
            err
        } else if !t.filter.query.is_empty() || s.tag.is_some() {
            "Нет совпадений"
        } else {
            "Папка пуста"
        };
        line(
            ui,
            rect(files.left() + 18., files.top() + 24., w - 34., 30.),
            text,
            14.,
            if t.error.is_some() { RED } else { MUTED },
            false,
        );
        return None;
    }
    let mut body = child(ui, files, "scroll");
    let mut scroll = ScrollArea::vertical()
        .auto_shrink([false, false])
        .id_salt(("list", gallery));
    if std::mem::take(&mut t.reset_scroll) {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    let mut open = None;
    scroll.show_rows(&mut body, rh, total.div_ceil(columns), |ui, range| {
        for row in range {
            let (rr, _) = ui.allocate_exact_size(vec2(w, rh), Sense::hover());
            for col in 0..columns {
                let index = row * columns + col;
                if index >= total {
                    break;
                }
                let pos = if s.tag.is_some() { ids[index] } else { index };
                let i = t.rows[pos];
                let area = rect(rr.left() + col as f32 * width, rr.top(), width, rh)
                    .shrink2(if gallery { vec2(4., 4.) } else { vec2(4., 0.) });
                let resp = ui.interact(area, ui.id().with(("entry", i)), Sense::click_and_drag());
                if !t.archive && resp.drag_started_by(PointerButton::Primary) {
                    if !t.selected.contains(&i) {
                        t.select(pos, false, false);
                    }
                    s.drag = Some((t.path.clone(), t.names()));
                }
                if !t.archive
                    && t.all[i].is_dir()
                    && s.drop_point
                        .is_some_and(|p| area.contains(p) && files.contains(p))
                {
                    s.drop_folder = Some(t.path.join(t.all[i].name.as_ref()));
                    stroke(ui, area, LILAC, 4);
                }
                if menu_point.is_some_and(|p| area.contains(p)) {
                    on_entry = true;
                    if !t.selected.contains(&i) {
                        t.select(pos, false, false);
                    }
                }
                if resp.clicked() || resp.double_clicked() {
                    let m = ui.input(|s| s.modifiers);
                    t.select(pos, m.command, m.shift && s.tag.is_none());
                    if resp.double_clicked() {
                        open = Some(i);
                    }
                }
                if hover_pos.is_some_and(|p| area.contains(p)) {
                    s.hover_target = crate::native_menu::Target::hovered(t, Some(i));
                }
                let e = &t.all[i];
                if s.hover_preview
                    && !t.archive
                    && s.menu.is_none()
                    && media::supported(e)
                    && resp.hovered()
                    && s.running.is_none()
                    && s.waiting.is_none()
                    && ctx.input(|i| i.focused && !i.pointer.any_down())
                {
                    s.hovered = true;
                    let now = ctx.input(|i| i.time);
                    let id = resp.id.with(t.generation);
                    let (_, start) = *s.hover_since.get_or_insert((id, now));
                    if s.hover_since.is_some_and(|(key, _)| key != id) {
                        s.hover_since = Some((id, now));
                        ctx.request_repaint_after(std::time::Duration::from_millis(450));
                    } else if now - start < 0.45 {
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                            0.45 - (now - start),
                        ));
                    } else if !t.archive
                        && let Some(photo) = s.cache.get(&ctx, &t.path, e)
                    {
                        Tooltip::for_widget(&resp).at_pointer().gap(18.).show(|ui| {
                            let size = photo.texture.size_vec2();
                            let (area, _) = ui.allocate_exact_size(size, Sense::hover());
                            thumb(ui, area, photo);
                            ui.label(format!("{}    {}", e.shown(), photo.info));
                        });
                    }
                }
                let sel = t.selected.contains(&i);
                if sel || resp.hovered() {
                    fill(ui, area, if sel { rgb(0x262528) } else { HOVER }, 5);
                }
                if sel {
                    stroke(ui, area, rgb(0x95769c), 5);
                }
                let x = area.left();
                let y = area.top();
                let tag = s.tags.get(&t.path.join(e.name.as_ref())).copied();
                if let Some(id) = tag {
                    ui.painter()
                        .circle_filled(area.right_top() + vec2(-8., 8.), 3., TAGS[id].1);
                }
                if gallery {
                    let img = rect(x + 10., y + 5., area.width() - 20., area.height() - 59.);
                    if !t.archive
                        && let Some(photo) = s.cache.get(&ctx, &t.path, e)
                    {
                        thumb(ui, img, photo);
                    } else {
                        file_icon(ui, img, e, true);
                    }
                    let label = rect(x + 6., area.bottom() - 42., area.width() - 12., 29.);
                    let length = ui
                        .painter()
                        .layout_no_wrap(e.name.to_string(), face(12.5, false), TEXT)
                        .size()
                        .x
                        .min(label.width());
                    line(
                        ui,
                        Rect::from_center_size(label.center(), vec2(length + 1., label.height())),
                        e.shown(),
                        12.5,
                        TEXT,
                        false,
                    );
                } else {
                    file_icon(ui, rect(x + 9., y, 23., rh), e, false);
                    line(
                        ui,
                        rect(x + 37., y, name - 45., rh),
                        e.shown(),
                        14.,
                        if e.is_symlink() { MUTED } else { TEXT },
                        false,
                    );
                    let mut a = x + name + 11.;
                    if date > 0. {
                        if let Some(mark) = marks.and_then(|m| m.get(&e.name)) {
                            let (word, c) = diff(mark);
                            line(ui, rect(a, y, date - 10., rh), word, 13., c, false);
                        } else {
                            line(
                                ui,
                                rect(a, y, date - 10., rh),
                                if t.archive {
                                    String::new()
                                } else {
                                    format::datetime_full(e.modified_ms)
                                },
                                13.,
                                SUB,
                                false,
                            );
                        }
                        a += date;
                    }
                    if ty > 0. {
                        line(ui, rect(a, y, ty - 10., rh), kind(e), 13., SUB, false);
                        a += ty;
                    }
                    if size > 0. {
                        if e.is_dir() && t.archive {
                            continue;
                        }
                        if e.is_dir() {
                            let path = t.path.join(e.name.as_ref());
                            let label = s
                                .values
                                .get(&path)
                                .map(String::as_str)
                                .unwrap_or("Вычислить");
                            let b = rect(a - 7., y, 83., rh);
                            let click = ui.interact(b, ui.id().with(("size", i)), Sense::click());
                            line(
                                ui,
                                b,
                                label,
                                12.5,
                                if click.hovered() { LILAC } else { MUTED },
                                false,
                            );
                            if click.clicked() && s.calc.is_none() {
                                let p = path.clone();
                                s.calc =
                                    Some((path, model::run(&ctx, move || media::folder_size(&p))));
                            }
                        } else {
                            line(
                                ui,
                                rect(a - 7., y, 87., rh),
                                format::size(e.size),
                                13.,
                                SUB,
                                false,
                            );
                        }
                    }
                }
                if !s.hover_preview || !media::supported(e) || t.archive {
                    resp.on_hover_text(e.shown());
                }
            }
        }
    });
    if menu_point.is_some() && !on_entry {
        t.selected.clear();
    }
    open
}
