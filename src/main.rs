#![cfg_attr(not(test), windows_subsystem = "windows")]
mod files;
mod media;
mod model;
#[cfg(test)]
mod tests;
mod view;

use eframe::egui::*;
use files::{Action, Job};
use model::Pane;
use rf_core::panecompare::{self, Comparison, Item};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use view::*;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1264., 795.])
            .with_decorations(false)
            .with_min_inner_size([900., 490.])
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native(
        "RustyFiles Lite",
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            rf_core::format::set_units(rf_core::format::units_for("ru"));
            let mut args = std::env::args_os().skip(1).map(PathBuf::from);
            let home = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\"));
            let left = args.next().unwrap_or(home);
            let other = args.next();
            let split = other.is_some();
            let right = other.unwrap_or_else(|| left.join("Downloads"));
            let right = if files::check(&right).is_ok_and(|m| m.is_dir()) {
                right
            } else {
                left.clone()
            };
            let mut desk = Desk::new(&cc.egui_ctx, left, right);
            desk.shell.split = split;
            Ok(Box::new(desk))
        }),
    )
}

fn icon() -> IconData {
    let mut rgba = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            let tab = (10..30).contains(&x) && (13..24).contains(&y);
            let folder = (10..54).contains(&x) && (19..50).contains(&y);
            let middle = (29..34).contains(&x) && y >= 26;
            rgba.extend_from_slice(if (tab || folder) && !middle {
                if y < 26 {
                    &[226, 179, 246, 255]
                } else {
                    &[249, 252, 255, 255]
                }
            } else if !(7..57).contains(&x) && !(7..57).contains(&y) {
                &[0, 0, 0, 0]
            } else {
                &[86, 54, 100, 255]
            });
        }
    }
    IconData {
        rgba,
        width: 64,
        height: 64,
    }
}

type ComparisonKey = [(usize, u64, PathBuf); 2];

struct Desk {
    shell: Shell,
    want_path: bool,
    panes: [Pane; 2],
    active: usize,
    drives: Vec<PathBuf>,
    hidden: bool,
    compare: bool,
    stats: Option<(ComparisonKey, Comparison)>,
    pending: Option<Job>,
    first: bool,
    working: Option<Receiver<Result<usize, String>>>,
    status: String,
    failed: bool,
}

fn label(a: Action) -> &'static str {
    match a {
        Action::New => "Новая папка",
        Action::Copy => "Копировать",
        Action::Move => "Переместить",
        Action::Recycle => "В корзину",
        Action::Rename => "Переименовать",
    }
}

impl Desk {
    fn new(ctx: &Context, left: PathBuf, right: PathBuf) -> Self {
        let drives = files::drives();
        Self {
            shell: Shell::new(&drives),
            want_path: false,
            panes: [Pane::new(ctx, left), Pane::new(ctx, right)],
            active: 0,
            drives,
            hidden: false,
            compare: false,
            stats: None,
            pending: None,
            first: false,
            working: None,
            status: String::new(),
            failed: false,
        }
    }
    fn enabled(&self, a: Action) -> bool {
        let t = self.panes[self.active].current();
        if !t.ready() || self.working.is_some() || self.pending.is_some() {
            return false;
        }
        match a {
            Action::New => true,
            Action::Rename => t.selected.len() == 1,
            Action::Copy | Action::Move => {
                !t.selected.is_empty() && self.panes[1 - self.active].current().ready()
            }
            Action::Recycle => !t.selected.is_empty(),
        }
    }
    fn ask(&mut self, a: Action) {
        if !self.enabled(a) {
            return;
        }
        let t = self.panes[self.active].current();
        let names = if a == Action::New { vec![] } else { t.names() };
        let input = if a == Action::Rename {
            names[0].clone()
        } else {
            String::new()
        };
        self.pending = Some(Job {
            action: a,
            source: t.path.clone(),
            target: self.panes[1 - self.active].current().path.clone(),
            names,
            input,
        });
        self.first = true;
    }
    fn dialog(&mut self, ctx: &Context) {
        let Some(job) = self.pending.as_mut() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let response = Modal::new(Id::new("confirm")).show(ctx, |ui| {
            ui.set_width(460.);
            ui.heading(label(job.action));
            ui.label(job.source.display().to_string());
            if !job.names.is_empty() {
                ui.label(format!("Выбрано  {}", job.names.len()));
                ScrollArea::vertical().max_height(130.).show(ui, |ui| {
                    for name in &job.names {
                        ui.label(RichText::new(name).strong());
                    }
                });
            }
            let mut ok = true;
            match job.action {
                Action::New | Action::Rename => {
                    let r = ui.add_sized(
                        [ui.available_width(), 32.],
                        TextEdit::singleline(&mut job.input).hint_text("Введите имя"),
                    );
                    if self.first {
                        r.request_focus();
                    }
                    ok = files::valid_name(&job.input).is_ok()
                        && job.names.first() != Some(&job.input);
                    if !ok && !job.input.is_empty() {
                        ui.colored_label(RED, "Введите другое допустимое имя.");
                    }
                    submit = ok && r.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter));
                }
                Action::Copy | Action::Move => {
                    ui.label(
                        RichText::new(format!("В папку  {}", job.target.display())).color(BLUE),
                    );
                    ui.label("При совпадении имён операция остановится без замены.");
                }
                Action::Recycle => {
                    ui.colored_label(RED, "Отправить выбранные объекты в корзину Windows?");
                }
            }
            ui.add_space(6.);
            ui.horizontal(|ui| {
                cancel = ui.button("Отмена").clicked();
                let color = if job.action == Action::Recycle {
                    RED
                } else {
                    BLUE
                };
                submit |= ui
                    .add_enabled(
                        ok,
                        Button::new(RichText::new(label(job.action)).color(WHITE)).fill(color),
                    )
                    .clicked();
            });
        });
        self.first = false;
        if cancel || response.should_close() {
            self.pending = None;
        } else if submit {
            let job = self.pending.take().unwrap();
            self.failed = false;
            self.status = format!("{}…", label(job.action));
            self.working = Some(model::run(ctx, move || job.run()));
        }
    }
    fn refresh(&mut self, ctx: &Context) {
        self.drives = files::drives();
        self.shell.measure(&self.drives);
        self.shell.values.clear();
        self.shell.calc = None;
        self.shell.cache = Default::default();
        for p in &mut self.panes {
            for t in &mut p.tabs {
                t.refresh(ctx);
            }
        }
        self.stats = None;
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.working {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            use std::sync::mpsc::TryRecvError::*;
            let result = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(Empty) => None,
                Err(Disconnected) => Some(Err("Операция прервана".into())),
            };
            if let Some(r) = result {
                self.failed = r.is_err();
                self.status = match r {
                    Ok(n) => format!("Готово. Обработано объектов  {n}"),
                    Err(e) => {
                        format!("{e}. Проверьте обе папки, часть изменений могла сохраниться.")
                    }
                };
                self.working = None;
                if !self.failed {
                    self.shell.clipboard = None;
                }
                self.refresh(ctx);
            }
        }
        for pane in &mut self.panes {
            let t = pane.tab();
            t.poll();
            if t.filter.show_hidden != self.hidden {
                t.filter.show_hidden = self.hidden;
                t.rebuild();
            }
        }
        if self.compare && self.panes.iter().all(|p| p.current().ready()) {
            let key = self
                .panes
                .each_ref()
                .map(|p| (p.index, p.current().generation, p.current().path.clone()));
            if self.stats.as_ref().is_none_or(|(k, _)| *k != key) {
                let [left, right] = self.panes.each_ref().map(|p| {
                    let tab = p.current();
                    tab.rows
                        .iter()
                        .map(|&i| Item::of(&tab.all[i]))
                        .collect::<Vec<_>>()
                });
                self.stats = Some((
                    key,
                    panecompare::compare(&left, &right, &Default::default()),
                ));
            }
        } else {
            self.stats = None;
        }
    }
    fn keys(&mut self, ctx: &Context) -> Option<&'static str> {
        if self.pending.is_some() || self.working.is_some() {
            return None;
        }
        let ctrl = |k| ctx.input(|i| i.modifiers.command && i.key_pressed(k));
        if ctrl(Key::L) {
            return Some("path");
        }
        if ctrl(Key::F) {
            return Some("filter");
        }
        if ctx.wants_keyboard_input() {
            return None;
        }
        let key = |k| ctx.input(|i| i.key_pressed(k));
        let p = &mut self.panes[self.active];
        if ctrl(Key::T) {
            p.add(ctx);
        }
        if ctrl(Key::W) {
            p.close(p.index);
        }
        if ctrl(Key::A) {
            let t = p.tab();
            t.selected = t
                .rows
                .iter()
                .copied()
                .filter(|&i| {
                    self.shell.tag.is_none_or(|tag| {
                        self.shell.tags.get(&t.path.join(t.all[i].name.as_ref())) == Some(&tag)
                    })
                })
                .collect();
        }
        if key(Key::Backspace) {
            p.tab().travel(ctx, true);
        }
        if key(Key::Escape) {
            p.tab().selected.clear();
        }
        if key(Key::F5) {
            self.refresh(ctx);
        }
        for (k, a) in [
            (Key::F2, Action::Rename),
            (Key::F6, Action::Move),
            (Key::F7, Action::New),
            (Key::Delete, Action::Recycle),
        ] {
            if key(k) {
                if a == Action::Move && !self.shell.split {
                    self.keep(a);
                    continue;
                }
                self.ask(a);
            }
        }
        if ctrl(Key::N) {
            self.ask(Action::New);
        }
        None
    }
}
impl eframe::App for Desk {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.draw(ctx);
    }
}
