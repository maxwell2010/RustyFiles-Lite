use crate::files::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Example(PathBuf);
impl Example {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rf-lite-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("A")).unwrap();
        fs::create_dir(path.join("B")).unwrap();
        Self(path)
    }
    fn job(&self, action: Action, names: &[&str], input: &str) -> Job {
        Job {
            action,
            source: self.0.join("A"),
            target: self.0.join("B"),
            names: names.iter().map(|x| x.to_string()).collect(),
            input: input.into(),
        }
    }
}
impl Drop for Example {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn rejects_special_names_and_network() {
    for name in [
        "..",
        r"..\oops",
        "CON.txt",
        "LPT1",
        "aux",
        "bad.",
        "file:stream",
        "ok\u{202e}exe",
        "",
    ] {
        assert!(valid_name(name).is_err(), "{name}");
    }
    for p in [
        r"\\example.invalid\test",
        r"\\?\C:\",
        r"C:test",
        "D:",
        r"..\docs",
    ] {
        assert!(check(p.as_ref()).is_err());
    }
}

#[test]
fn copy_tree_rename_and_move() {
    let t = Example::new();
    let data = b"RustyFiles Lite\0\x01";
    t.job(Action::New, &[], "Проект").run().unwrap();
    fs::write(t.0.join("A/Проект/readme.txt"), data).unwrap();
    t.job(Action::Copy, &["Проект"], "").run().unwrap();
    assert_eq!(fs::read(t.0.join("B/Проект/readme.txt")).unwrap(), data);
    t.job(Action::Rename, &["Проект"], "Новое").run().unwrap();
    t.job(Action::Move, &["Новое"], "").run().unwrap();
    assert!(!t.0.join("A/Новое").exists());
    assert_eq!(fs::read(t.0.join("B/Новое/readme.txt")).unwrap(), data);
}

#[test]
fn conflicts_keep_both_originals() {
    let t = Example::new();
    for file in ["A/x.txt", "A/y.txt", "B/y.txt"] {
        fs::write(t.0.join(file), file).unwrap();
    }
    for action in [Action::Copy, Action::Move] {
        assert!(t.job(action, &["x.txt", "y.txt"], "").run().is_err());
        assert!(!t.0.join("B/x.txt").exists());
    }
    assert!(t.job(Action::Rename, &["x.txt"], "y.txt").run().is_err());
    assert!(t.job(Action::New, &[], "../Escape").run().is_err());
    for file in ["A/x.txt", "A/y.txt", "B/y.txt"] {
        assert_eq!(fs::read_to_string(t.0.join(file)).unwrap(), file);
    }
}
#[test]
fn refuses_recursive_destination() {
    let t = Example::new();
    fs::create_dir_all(t.0.join("A/tree/sub")).unwrap();
    let mut job = t.job(Action::Copy, &["tree"], "");
    job.target = t.0.join("A/tree/sub");
    assert!(job.run().is_err());
    assert!(!job.target.join("tree").exists());
}
#[test]
fn filters_and_sorts_actual_folder() {
    let t = Example::new();
    for file in ["фото10.txt", "фото2.txt", "фото1.csv"] {
        fs::write(t.0.join("A").join(file), b"ok").unwrap();
    }
    let mut entries = list(&t.0.join("A")).unwrap();
    let filter = rf_core::entry::Filter {
        query: "ФОТО ext:txt".into(),
        ..Default::default()
    };
    entries.retain(|e| filter.accepts(e));
    entries.sort_by(|x, y| rf_core::SortSpec::default().compare(x, y));
    assert_eq!(
        entries.iter().map(|e| &*e.name).collect::<Vec<_>>(),
        ["фото2.txt", "фото10.txt"]
    );
}
#[test]
fn run_is_blocked_for_programs_and_shortcuts() {
    let t = Example::new();
    for file in [
        "test.exe",
        "link.lnk",
        "other.cmd",
        "launch.ps1",
        "link.url",
    ] {
        let path = t.0.join("A").join(file);
        fs::write(&path, []).unwrap();
        assert_eq!(
            open_document(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
}
#[test]
fn panes_navigation_and_modal() {
    use eframe::egui;
    let t = Example::new();
    fs::write(t.0.join("A/alpha.txt"), b"abc").unwrap();
    fs::write(t.0.join("A/beta.txt"), b"def").unwrap();
    let ctx = egui::Context::default();
    crate::view::style(&ctx);
    let mut desk = crate::Desk::new(&ctx, t.0.join("A"), t.0.join("B"));
    let frame = |desk: &mut crate::Desk| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1220., 750.),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| desk.draw(ctx));
        assert!(!output.shapes.is_empty());
    };
    desk.compare = true;
    for _ in 0..150 {
        frame(&mut desk);
        if desk.stats.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(desk.stats.as_ref().unwrap().1.left.summary.unique, 2);
    let tab = desk.panes[0].tab();
    tab.select(0, false, false);
    tab.select(1, false, true);
    assert_eq!(tab.names(), ["alpha.txt", "beta.txt"]);
    desk.ask(Action::Recycle);
    frame(&mut desk);
    assert!(desk.pending.is_some());
    assert!(t.0.join("A/alpha.txt").exists());
    desk.pending = None;
    desk.panes[0].add(&ctx);
    desk.panes[0].tab().navigate(&ctx, t.0.join("B"));
    desk.panes[0].tab().travel(&ctx, true);
    assert_eq!(desk.panes[0].current().path, t.0.join("A"));
    desk.panes[0].close(1);
    assert_eq!(desk.panes[0].tabs.len(), 1);
    assert_eq!(desk.panes[0].current().selected.len(), 2);
}

#[test]
fn local_thumbnail_formats_and_limits() {
    use crate::media;
    let t = Example::new();
    for ext in ["jpg", "png", "webp"] {
        let path = t.0.join(format!("A/sample.{ext}"));
        image::RgbImage::new(640, 320).save(&path).unwrap();
        let (thumb, info) = media::decode(&path).unwrap();
        assert_eq!(thumb.size, [420, 210]);
        assert!(info.contains("640 × 320"));
    }
    let file = t.0.join("A/invalid.png");
    fs::write(&file, b"broken").unwrap();
    assert!(media::decode(&file).is_err());
    image::RgbImage::new(8193, 1).save(&file).unwrap();
    assert!(media::decode(&file).is_err());
    fs::File::create(&file)
        .unwrap()
        .set_len(24 * 1024 * 1024 + 1)
        .unwrap();
    assert!(media::decode(&file).is_err());
}
#[test]
fn file_hash_and_recursive_size() {
    let t = Example::new();
    let file = t.0.join("A/file.txt");
    fs::write(&file, b"abc").unwrap();
    assert_eq!(
        crate::media::hash(&file).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        crate::media::folder_size(&t.0).unwrap(),
        rf_core::format::size(3)
    );
    assert!(crate::media::hash(&t.0).is_err());
}
#[test]
fn speed_test_records_four_local_operations() {
    let times = crate::media::benchmark().unwrap();
    assert!(times.iter().all(|n| n.is_finite() && *n > 0.));
}
#[test]
fn gallery_filter_and_internal_copy() {
    use eframe::egui::*;
    let t = Example::new();
    for name in ["apple.png", "pear.png"] {
        image::RgbImage::new(16, 16)
            .save(t.0.join("A").join(name))
            .unwrap();
    }
    let ctx = Context::default();
    crate::view::style(&ctx);
    let mut desk = crate::Desk::new(&ctx, t.0.join("A"), t.0.join("B"));
    let frame = |desk: &mut crate::Desk, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 490.))),
            events,
            modifiers: Modifiers::COMMAND,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| desk.draw(ctx));
        assert!(!output.shapes.is_empty());
    };
    for _ in 0..150 {
        frame(&mut desk, vec![]);
        if desk.panes.iter().all(|p| p.current().ready()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(desk.shell.gallery && desk.shell.details);
    desk.shell.tags.insert(t.0.join("A/pear.png"), 1);
    desk.shell.tag = Some(1);
    frame(
        &mut desk,
        vec![Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
    );
    assert_eq!(desk.panes[0].current().names(), ["pear.png"]);
    frame(&mut desk, vec![Event::Copy]);
    desk.active = 1;
    frame(&mut desk, vec![]);
    assert!(!desk.shell.gallery && !desk.shell.details);
    frame(&mut desk, vec![Event::Paste(String::new())]);
    let job = desk.pending.take().unwrap();
    assert_eq!(job.target, t.0.join("B"));
    assert_eq!(job.names, ["pear.png"]);
    assert!(!job.target.join("pear.png").exists());
    job.run().unwrap();
    assert!(t.0.join("B/pear.png").exists());
    assert!(!t.0.join("B/apple.png").exists());
}

#[test]
fn desktop_pointer_navigation() {
    use eframe::egui::*;
    let t = Example::new();
    fs::write(t.0.join("A/readme.txt"), b"sample").unwrap();
    let ctx = Context::default();
    crate::view::style(&ctx);
    let mut desk = crate::Desk::new(&ctx, t.0.join("A"), t.0.join("B"));
    let frame = |desk: &mut crate::Desk, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1264., 520.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| desk.draw(ctx));
    };
    for _ in 0..150 {
        frame(&mut desk, vec![]);
        if desk.panes[0].current().ready() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let click = |desk: &mut crate::Desk, x, y| {
        let pos = pos2(x, y);
        frame(desk, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                desk,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        frame(desk, vec![]);
    };
    click(&mut desk, 300., 180.);
    assert_eq!(desk.panes[0].current().names(), ["readme.txt"]);
    click(&mut desk, 1231., 108.);
    assert!(desk.shell.details);
    click(&mut desk, 1195., 108.);
    assert!(desk.shell.gallery);
    click(&mut desk, 53., 488.);
    assert!(desk.shell.settings);
    click(&mut desk, 1220., 62.);
    assert!(!desk.shell.settings);
    click(&mut desk, 285., 22.);
    assert_eq!(desk.panes[0].tabs.len(), 2);
}

#[test]
fn right_click_selection_and_menu_commands() {
    use eframe::egui::*;
    let t = Example::new();
    for name in ["alpha.txt", "beta.txt", "single.txt"] {
        fs::write(t.0.join("A").join(name), b"sample").unwrap();
    }
    let ctx = Context::default();
    crate::view::style(&ctx);
    let mut desk = crate::Desk::new(&ctx, t.0.join("A"), t.0.join("B"));
    let frame = |desk: &mut crate::Desk, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1162., 720.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| desk.draw(ctx));
    };
    for _ in 0..150 {
        frame(&mut desk, vec![]);
        if desk.panes.iter().all(|p| p.current().ready()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let click = |desk: &mut crate::Desk, x, y, button| {
        let pos = pos2(x, y);
        frame(desk, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                desk,
                vec![Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        frame(desk, vec![]);
        frame(desk, vec![]);
    };
    use PointerButton::{Primary, Secondary};
    desk.shell.windows_menu = true;
    click(&mut desk, 360., 180., Secondary);
    assert_eq!(
        desk.shell.native_request.take(),
        Some((pos2(360., 180.), false))
    );
    assert!(desk.shell.menu.is_none());
    assert_eq!(desk.panes[0].current().names(), ["alpha.txt"]);
    click(&mut desk, 365., 440., Secondary);
    assert!(desk.shell.native_request.take().is_some());
    assert!(desk.panes[0].current().selected.is_empty());
    desk.shell.windows_menu = false;
    let tab = desk.panes[0].tab();
    tab.select(0, false, false);
    tab.select(1, true, false);
    click(&mut desk, 360., 180., Secondary);
    assert!(desk.shell.menu.is_some());
    assert_eq!(desk.panes[0].current().selected.len(), 2);
    click(&mut desk, 425., 273., Primary);
    assert_eq!(desk.shell.clipboard.as_ref().unwrap().2.len(), 2);
    assert!(desk.shell.menu.is_none());
    click(&mut desk, 360., 240., Secondary);
    assert_eq!(desk.panes[0].current().names(), ["single.txt"]);
    click(&mut desk, 300., 180., Secondary);
    assert!(desk.shell.menu.is_some());
    assert_eq!(desk.panes[0].current().names(), ["alpha.txt"]);
    click(&mut desk, 365., 440., Primary);
    assert_eq!(desk.pending.as_ref().unwrap().action, Action::Recycle);
    assert!(t.0.join("A/alpha.txt").exists());
    desk.pending = None;
    frame(&mut desk, vec![]);
    frame(&mut desk, vec![]);
    desk.shell.gallery = true;
    click(&mut desk, 260., 190., Secondary);
    assert!(desk.shell.menu.is_some());
    assert_eq!(desk.panes[0].current().names(), ["alpha.txt"]);
    click(&mut desk, 600., 530., Secondary);
    assert!(desk.shell.menu.is_some());
    assert!(desk.panes[0].current().selected.is_empty());
    click(&mut desk, 75., 25., Primary);
    assert!(desk.shell.menu.is_none());
    desk.shell.split = true;
    desk.shell.gallery = false;
    frame(&mut desk, vec![]);
    click(&mut desk, 760., 250., Secondary);
    assert_eq!(desk.active, 1);
    assert!(desk.shell.menu.is_some());
    click(&mut desk, 820., 272., Primary);
    assert_eq!(desk.pending.as_ref().unwrap().action, Action::New);
    assert_eq!(desk.pending.as_ref().unwrap().source, t.0.join("B"));
}
