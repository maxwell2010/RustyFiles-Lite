use crate::files;
use eframe::egui;
use rf_core::{Entry, SortSpec, entry::Filter};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

pub fn run<T: Send + 'static>(
    ctx: &egui::Context,
    job: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Receiver<Result<T, String>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(job().map_err(|e| e.to_string()));
        ctx.request_repaint();
    });
    rx
}

pub struct Tab {
    pub path: PathBuf,
    pub address: String,
    pub filter: Filter,
    pub sort: SortSpec,
    pub all: Vec<Entry>,
    pub rows: Vec<usize>,
    pub selected: BTreeSet<usize>,
    pub error: Option<String>,
    pub reset_scroll: bool,
    pub generation: u64,
    anchor: Option<usize>,
    pending: Option<Receiver<Result<Vec<Entry>, String>>>,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
}

impl Tab {
    pub fn new(ctx: &egui::Context, path: PathBuf) -> Self {
        let mut tab = Self {
            address: path.display().to_string(),
            path,
            filter: Default::default(),
            sort: Default::default(),
            all: Vec::new(),
            rows: Vec::new(),
            selected: BTreeSet::new(),
            error: None,
            anchor: None,
            pending: None,
            back: vec![],
            forward: vec![],
            reset_scroll: true,
            generation: 0,
        };
        tab.refresh(ctx);
        tab
    }
    pub fn navigate(&mut self, ctx: &egui::Context, path: PathBuf) {
        if path != self.path {
            self.back.push(self.path.clone());
            self.forward.clear();
            self.path = path;
            self.filter.query.clear();
        }
        self.refresh(ctx);
    }
    pub fn travel(&mut self, ctx: &egui::Context, prev: bool) {
        let (from, to) = if prev {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        if let Some(path) = from.pop() {
            to.push(std::mem::replace(&mut self.path, path));
            self.filter.query.clear();
            self.refresh(ctx);
        }
    }
    pub fn refresh(&mut self, ctx: &egui::Context) {
        self.address = self.path.display().to_string();
        self.all.clear();
        self.rows.clear();
        self.selected.clear();
        self.error = None;
        self.anchor = None;
        self.generation += 1;
        let path = self.path.clone();
        self.pending = Some(run(ctx, move || files::list(&path)));
    }
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
    pub fn ready(&self) -> bool {
        !self.loading() && self.error.is_none()
    }
    pub fn poll(&mut self) {
        use mpsc::TryRecvError::*;
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(Empty) => return,
            Err(Disconnected) => self.error = Some("Чтение прервано".into()),
            Ok(Err(err)) => self.error = Some(err),
            Ok(Ok(items)) => {
                self.all = items;
                self.rebuild();
            }
        }
        self.pending = None;
    }
    pub fn rebuild(&mut self) {
        self.rows = (0..self.all.len())
            .filter(|&i| self.filter.accepts(&self.all[i]))
            .collect();
        self.rows
            .sort_unstable_by(|&a, &b| self.sort.compare(&self.all[a], &self.all[b]));
        self.selected.retain(|&i| self.filter.accepts(&self.all[i]));
        self.anchor = None;
        self.reset_scroll = true;
        self.generation += 1;
    }
    pub fn select(&mut self, row: usize, ctrl: bool, shift: bool) {
        if !ctrl {
            self.selected.clear();
        }
        if shift && let Some(a) = self.anchor {
            self.selected.extend(&self.rows[a.min(row)..=a.max(row)]);
        } else {
            let idx = self.rows[row];
            if !self.selected.insert(idx) {
                self.selected.remove(&idx);
            }
            self.anchor = Some(row);
        }
    }
    pub fn names(&self) -> Vec<String> {
        self.selected
            .iter()
            .map(|&i| self.all[i].name.to_string())
            .collect()
    }
    pub fn title(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

pub struct Pane {
    pub tabs: Vec<Tab>,
    pub index: usize,
}
impl Pane {
    pub fn new(ctx: &egui::Context, path: PathBuf) -> Self {
        Self {
            tabs: vec![Tab::new(ctx, path)],
            index: 0,
        }
    }
    pub fn current(&self) -> &Tab {
        &self.tabs[self.index]
    }
    pub fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.index]
    }
    pub fn add(&mut self, ctx: &egui::Context) {
        if self.tabs.len() >= 8 {
            return;
        }
        self.tabs.push(Tab::new(ctx, self.current().path.clone()));
        self.index = self.tabs.len() - 1;
    }
    pub fn close(&mut self, i: usize) {
        if self.tabs.len() > 1 {
            self.tabs.remove(i);
            if self.index > i || self.index == self.tabs.len() {
                self.index -= 1;
            }
        }
    }
}
