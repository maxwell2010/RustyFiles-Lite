use crate::model::{Pane, Tab};
use eframe::egui::*;
use rf_core::{
    SortDir, SortKey, format,
    panecompare::{Mark, Marks},
};
use std::path::PathBuf;

pub const INK: Color32 = Color32::from_rgb(27, 42, 63);
pub const BLUE: Color32 = Color32::from_rgb(28, 92, 190);
pub const PALE: Color32 = Color32::from_rgb(226, 239, 255);
pub const MUTED: Color32 = Color32::from_rgb(85, 104, 126);
pub const LINE: Color32 = Color32::from_rgb(218, 226, 236);
pub const BG: Color32 = Color32::from_rgb(241, 245, 250);
pub const RED: Color32 = Color32::from_rgb(166, 49, 60);
pub const GREEN: Color32 = Color32::from_rgb(0, 116, 91);
pub const WHITE: Color32 = Color32::WHITE;

pub fn style(ctx: &Context) {
    let mut s = Style {
        visuals: Visuals::light(),
        ..Default::default()
    };
    s.spacing.interact_size.y = 30.;
    s.spacing.item_spacing = vec2(6., 6.);
    s.spacing.button_padding = vec2(9., 5.);
    s.visuals.override_text_color = Some(INK);
    s.visuals.widgets.inactive.weak_bg_fill = BG;
    s.visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, LINE);
    s.visuals.widgets.hovered.weak_bg_fill = PALE;
    s.visuals.selection.bg_fill = PALE;
    s.visuals.selection.stroke = Stroke::new(1_f32, BLUE);
    s.visuals.extreme_bg_color = WHITE;
    s.visuals.window_fill = WHITE;
    s.visuals.panel_fill = BG;
    s.text_styles
        .insert(TextStyle::Body, FontId::proportional(14.5));
    s.text_styles
        .insert(TextStyle::Button, FontId::proportional(14.));
    ctx.set_theme(ThemePreference::Light);
    ctx.set_style_of(Theme::Light, s);
    // Load Windows UI fonts locally. The package redistributes only egui's built-in fonts.
    if let Some(dir) = std::env::var_os("WINDIR") {
        let fonts_dir = PathBuf::from(dir).join("Fonts");
        let mut fonts = FontDefinitions::default();
        for name in ["seguisym.ttf", "segoeui.ttf"] {
            if let Ok(bytes) = std::fs::read(fonts_dir.join(name)) {
                fonts
                    .font_data
                    .insert(name.into(), FontData::from_owned(bytes).into());
                fonts
                    .families
                    .get_mut(&FontFamily::Proportional)
                    .unwrap()
                    .insert(0, name.into());
            }
        }
        ctx.set_fonts(fonts);
    }
}

fn symbol(p: &Painter, pos: Pos2, folder: bool, link: bool) {
    let c = if link {
        MUTED
    } else if folder {
        Color32::from_rgb(228, 156, 40)
    } else {
        Color32::from_rgb(84, 131, 199)
    };
    let r = |x, y, w, h| Rect::from_min_size(pos + vec2(x, y), vec2(w, h));
    if folder {
        p.rect_filled(r(0., 2., 9., 6.), 2., c);
        p.rect_filled(r(0., 5., 19., 12.), 2., c);
        p.rect_filled(
            r(0., 7., 19., 10.),
            2.,
            if link {
                LINE
            } else {
                Color32::from_rgb(255, 195, 78)
            },
        );
    } else {
        p.rect_stroke(
            r(2., 1., 14., 17.),
            2.,
            Stroke::new(1.3_f32, c),
            StrokeKind::Inside,
        );
        for y in [6., 10., 14.] {
            p.rect_filled(r(5., y, 8., 1.), 0., c);
        }
    }
    if link {
        p.text(
            pos + vec2(16., 12.),
            Align2::CENTER_CENTER,
            "!",
            FontId::proportional(13.),
            RED,
        );
    }
}

fn mark(m: Mark) -> (&'static str, Color32) {
    match m {
        Mark::Unique => ("Только здесь", BLUE),
        Mark::Newer => ("Новее", GREEN),
        Mark::Older => ("Старее", MUTED),
        _ => ("Различия", RED),
    }
}

fn table(ui: &mut Ui, tab: &mut Tab, marks: Option<&Marks>) -> Option<usize> {
    let w = ui.available_width() - 12.;
    let show_date = w >= 475.;
    let last = if show_date { 134. } else { 0. };
    let size = if w >= 335. { 92. } else { 0. };
    let name = w - last - size;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        for (k, text, width) in [
            (SortKey::Name, "Имя", name),
            (SortKey::Size, "Размер", size),
            (SortKey::Modified, "Изменено", last),
        ] {
            if width == 0. {
                continue;
            }
            let current = k == tab.sort.key;
            let arrow = if !current {
                ""
            } else if tab.sort.dir == SortDir::Asc {
                "  ↑"
            } else {
                "  ↓"
            };
            if ui
                .add_sized(
                    [width, 25.],
                    Button::new(
                        RichText::new(format!("{text}{arrow}"))
                            .color(if current { BLUE } else { MUTED })
                            .size(13.),
                    )
                    .frame(false),
                )
                .clicked()
            {
                tab.sort = tab.sort.toggled(k);
                tab.rebuild();
            }
        }
    });
    let height = (ui.available_height() - 38.).max(60.);
    let mut open = None;
    let mut scroll = ScrollArea::vertical()
        .id_salt("files")
        .auto_shrink([false, false])
        .max_height(height);
    if std::mem::take(&mut tab.reset_scroll) {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        if tab.rows.is_empty() {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), height),
                Layout::centered_and_justified(Direction::TopDown),
                |ui| {
                    if tab.loading() {
                        ui.spinner();
                    } else if let Some(err) = &tab.error {
                        ui.colored_label(RED, err);
                    } else {
                        ui.colored_label(
                            MUTED,
                            if tab.filter.query.is_empty() {
                                "Нет видимых файлов"
                            } else {
                                "Совпадений нет"
                            },
                        );
                    }
                },
            );
        } else {
            scroll.show_rows(ui, 32., tab.rows.len(), |ui, range| {
                for row in range {
                    let i = tab.rows[row];
                    let (r, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::click());
                    if response.clicked() || response.double_clicked() {
                        let (ctrl, shift) = ui.input(|s| (s.modifiers.command, s.modifiers.shift));
                        tab.select(row, ctrl, shift);
                        if response.double_clicked() {
                            open = Some(i);
                        }
                    }
                    let e = &tab.all[i];
                    let p = ui.painter();
                    let fill = if tab.selected.contains(&i) {
                        PALE
                    } else if response.hovered() {
                        BG
                    } else {
                        WHITE
                    };
                    p.rect_filled(r, 4., fill);
                    let y = r.center().y;
                    symbol(p, pos2(r.left() + 6., y - 10.), e.is_dir(), e.is_symlink());
                    let at = |x| pos2(r.left() + x, y);
                    let clipped = |a: f32, b: f32| {
                        p.with_clip_rect(r.intersect(Rect::from_min_max(
                            pos2(r.left() + a, r.top()),
                            pos2(r.left() + b, r.bottom()),
                        )))
                    };
                    clipped(29., name - 5.).text(
                        at(32.),
                        Align2::LEFT_CENTER,
                        e.shown(),
                        FontId::proportional(14.5),
                        if e.is_symlink() { MUTED } else { INK },
                    );
                    if size > 0. && !e.is_dir() {
                        clipped(name, name + size).text(
                            at(name + size - 9.),
                            Align2::RIGHT_CENTER,
                            format::size(e.size),
                            FontId::proportional(12.5),
                            MUTED,
                        );
                    }
                    if show_date {
                        if let Some(m) = marks.and_then(|m| m.get(&e.name)) {
                            let (word, c) = mark(m);
                            p.text(
                                at(name + size + 8.),
                                Align2::LEFT_CENTER,
                                word,
                                FontId::proportional(13.),
                                c,
                            );
                        } else {
                            p.text(
                                at(name + size + 8.),
                                Align2::LEFT_CENTER,
                                format::datetime_full(e.modified_ms),
                                FontId::proportional(12.5),
                                MUTED,
                            );
                        }
                    } else if let Some(m) = marks.and_then(|m| m.get(&e.name)) {
                        p.circle_filled(at(3.), 3., mark(m).1);
                    }
                    response.on_hover_ui(|ui| {
                        ui.label(e.shown());
                        if e.is_symlink() {
                            ui.label("Точка повторной обработки. Переход отключён.");
                        }
                        if let Some(m) = marks.and_then(|m| m.get(&e.name)) {
                            let (word, c) = mark(m);
                            ui.colored_label(c, word);
                        }
                    });
                }
            });
        }
    });
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Объектов  {}     Выбрано  {}",
                tab.rows.len(),
                tab.selected.len()
            ))
            .size(13.)
            .color(MUTED),
        );
        if let Some(m) = marks {
            ui.colored_label(BLUE, format!("Отличий  {}", m.summary.total()));
        }
    });
    open
}

pub struct Event {
    pub activate: bool,
    pub document: Option<PathBuf>,
}
pub fn pane(
    ui: &mut Ui,
    pane: &mut Pane,
    active: bool,
    drives: &[PathBuf],
    marks: Option<&Marks>,
    focus: Option<&str>,
) -> Event {
    let mut event = Event {
        activate: false,
        document: None,
    };
    let ctx = ui.ctx().clone();
    let box_area = Frame::new()
        .fill(WHITE)
        .stroke(Stroke::new(1_f32, if active { BLUE } else { LINE }))
        .corner_radius(9)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(pane.tabs.len() < 8, Button::new("+"))
                    .on_hover_text("Новая вкладка   Ctrl+T")
                    .clicked()
                {
                    pane.add(&ctx);
                }
                ScrollArea::horizontal()
                    .id_salt("tabs")
                    .max_height(35.)
                    .show(ui, |ui| {
                        let mut close = None;
                        for (i, t) in pane.tabs.iter().enumerate() {
                            let current = pane.index == i;
                            let label = t.title();
                            let mut short = label.chars().take(22).collect::<String>();
                            if short.len() < label.len() {
                                short.push('…');
                            }
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new(short)
                                            .color(if current { BLUE } else { MUTED })
                                            .strong(),
                                    )
                                    .fill(if current {
                                        PALE
                                    } else {
                                        BG
                                    }),
                                )
                                .on_hover_text(t.path.display().to_string())
                                .clicked()
                            {
                                pane.index = i;
                            }
                            if pane.tabs.len() > 1
                                && ui
                                    .small_button("×")
                                    .on_hover_text("Закрыть вкладку")
                                    .clicked()
                            {
                                close = Some(i);
                            }
                        }
                        if let Some(i) = close {
                            pane.close(i);
                        }
                    });
            });
            let tab = pane.tab();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                for (prev, arrow, tip) in [(true, "←", "Назад"), (false, "→", "Вперёд")]
                {
                    let enabled = if prev {
                        !tab.back.is_empty()
                    } else {
                        !tab.forward.is_empty()
                    };
                    if ui
                        .add_enabled(enabled, Button::new(arrow))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        tab.travel(&ctx, prev);
                    }
                }
                if ui
                    .add_enabled(tab.path.parent().is_some(), Button::new("↑"))
                    .on_hover_text("На уровень выше")
                    .clicked()
                    && let Some(p) = tab.path.parent()
                {
                    tab.navigate(&ctx, p.to_owned());
                }
                let drive = tab
                    .path
                    .display()
                    .to_string()
                    .chars()
                    .take(2)
                    .collect::<String>();
                ComboBox::from_id_salt("drive")
                    .width(52.)
                    .selected_text(drive)
                    .show_ui(ui, |ui| {
                        for d in drives {
                            if ui
                                .selectable_label(tab.path.starts_with(d), d.display().to_string())
                                .clicked()
                            {
                                tab.navigate(&ctx, d.clone());
                                event.activate = true;
                            }
                        }
                    });
                let address = ui.add_sized(
                    [ui.available_width(), 30.],
                    TextEdit::singleline(&mut tab.address)
                        .margin(vec2(7., 6.))
                        .clip_text(true),
                );
                if focus == Some("path") {
                    address.request_focus();
                }
                if address.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    tab.navigate(&ctx, PathBuf::from(tab.address.trim().trim_matches('"')));
                }
            });
            ui.horizontal(|ui| {
                let field = ui.add_sized(
                    [ui.available_width() - 36., 30.],
                    TextEdit::singleline(&mut tab.filter.query)
                        .hint_text("Фильтр по имени, *.pdf или ext:jpg,png")
                        .margin(vec2(7., 6.)),
                );
                if focus == Some("filter") {
                    field.request_focus();
                }
                let clear = ui
                    .add_enabled(!tab.filter.query.is_empty(), Button::new("×"))
                    .on_hover_text("Сбросить фильтр")
                    .clicked();
                if clear {
                    tab.filter.query.clear();
                }
                if clear || field.changed() {
                    tab.rebuild();
                }
            });
            if let Some(i) = table(ui, tab, marks) {
                let path = tab.path.join(tab.all[i].name.as_ref());
                if tab.all[i].is_dir() {
                    tab.navigate(&ctx, path);
                } else {
                    event.document = Some(path);
                }
            }
        });
    event.activate |= ui.input(|s| {
        s.pointer.any_pressed()
            && s.pointer
                .interact_pos()
                .is_some_and(|p| box_area.response.rect.contains(p))
    });
    event
}
