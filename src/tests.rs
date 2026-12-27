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
