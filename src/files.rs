//! Windows file operations. Never run a command line or replace a target.
use rf_core::{Entry, EntryKind, rename};
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path, PathBuf, Prefix};
use windows_sys::Win32::{
    Storage::FileSystem::{CopyFileW, GetDriveTypeW, GetLogicalDrives, MoveFileExW},
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

fn bad(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub fn drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char)))
        .filter(|root| local(root))
        .collect()
}

fn local(root: &Path) -> bool {
    // DRIVE_REMOVABLE or DRIVE_FIXED
    matches!(unsafe { GetDriveTypeW(wide(root).as_ptr()) }, 2 | 3)
}

pub fn valid_name(name: &str) -> io::Result<()> {
    rename::validate(name).map_err(|_| bad("Недопустимое имя для Windows"))?;
    if name
        .chars()
        .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Err(bad("Скрытый символ в имени"));
    }
    Ok(())
}

pub fn check(path: &Path) -> io::Result<fs::Metadata> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(bad("Введите полный путь с буквой диска"));
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
        return Err(bad("Доступны только локальные диски"));
    }
    let mut p = PathBuf::from(prefix.as_os_str());
    p.push(r"\");
    if !local(&p) {
        return Err(bad("Нужен локальный диск"));
    }
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(bad("Укажите прямой путь без .."));
        };
        valid_name(name.to_str().ok_or_else(|| bad("Некорректное имя"))?)?;
        p.push(name);
        let m = fs::symlink_metadata(&p)?;
        if m.file_attributes() & rf_core::attrs::REPARSE_POINT != 0 {
            return Err(bad("Переход по ссылкам и облачным точкам отключён"));
        }
    }
    fs::symlink_metadata(p)
}

pub fn list(path: &Path) -> io::Result<Vec<Entry>> {
    check(path)?;
    let mut result = Vec::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        let m = match item.metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let kind = if m.is_dir() {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        result.push(Entry::new(
            &name,
            kind,
            m.len(),
            rf_core::format::filetime_to_unix_ms(m.last_write_time()),
            rf_core::format::filetime_to_unix_ms(m.creation_time()),
            m.file_attributes(),
        ));
    }
    Ok(result)
}

// One producer walks the tree, two workers overlap file I/O. Bound the queue
// even for very wide folders and stop scheduling after the first error.
fn copy_batch(pairs: &[(PathBuf, PathBuf)]) -> io::Result<()> {
    use std::sync::{Mutex, mpsc};
    let (tx, rx) = mpsc::sync_channel::<(PathBuf, PathBuf)>(32);
    let rx = Mutex::new(rx);
    let error = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                loop {
                    let next = rx.lock().unwrap().recv();
                    let Ok((src, dst)) = next else { break };
                    if error.lock().unwrap().is_some() {
                        continue;
                    }
                    let result = (|| {
                        check(&src)?;
                        check(dst.parent().unwrap())?;
                        if unsafe { CopyFileW(wide(&src).as_ptr(), wide(&dst).as_ptr(), 1) } == 0 {
                            return Err(Error::last_os_error());
                        }
                        Ok(())
                    })();
                    if let Err(e) = result {
                        error.lock().unwrap().get_or_insert(e);
                    }
                }
            });
        }
        let mut todo = pairs.to_vec();
        while let Some((src, dst)) = todo.pop() {
            if error.lock().unwrap().is_some() {
                break;
            }
            if check(&src)?.is_dir() {
                check(dst.parent().unwrap())?;
                fs::create_dir(&dst)?;
                for child in fs::read_dir(src)? {
                    let child = child?;
                    let name = child.file_name();
                    valid_name(name.to_str().ok_or_else(|| bad("Некорректное имя"))?)?;
                    todo.push((child.path(), dst.join(name)));
                }
            } else {
                tx.send((src, dst))
                    .map_err(|_| Error::other("Копирование остановлено"))?;
            }
        }
        drop(tx);
        Ok::<_, Error>(())
    })?;
    error.into_inner().unwrap().map_or(Ok(()), Err)
}

fn ensure_separate(src: &Path, parent: &Path) -> io::Result<()> {
    let from = fs::canonicalize(src)?;
    let target = fs::canonicalize(parent)?;
    if target.ancestors().any(|a| {
        a.as_os_str().to_string_lossy().to_lowercase()
            == from.as_os_str().to_string_lossy().to_lowercase()
    }) {
        return Err(bad("Нельзя поместить папку внутрь себя"));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    New,
    Rename,
    Copy,
    Move,
    Recycle,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub action: Action,
    pub source: PathBuf,
    pub target: PathBuf,
    pub names: Vec<String>,
    pub input: String,
}

impl Job {
    pub fn run(&self) -> io::Result<usize> {
        if self.action == Action::New {
            check(&self.source)?;
            valid_name(&self.input)?;
            fs::create_dir(self.source.join(&self.input))?;
            return Ok(1);
        }
        if self.names.is_empty() || (self.action == Action::Rename && self.names.len() != 1) {
            return Err(bad("Проверьте выделение"));
        }
        if self.action == Action::Copy && crate::archive::locate(&self.source).is_some() {
            return crate::archive::extract(self);
        }
        // Check the whole selection before changing anything.
        let mut pairs = Vec::new();
        for name in &self.names {
            valid_name(name)?;
            let src = self.source.join(name);
            let meta = check(&src)?;
            let dst = match self.action {
                Action::Rename => {
                    valid_name(&self.input)?;
                    self.source.join(&self.input)
                }
                Action::Copy | Action::Move => {
                    check(&self.target)?;
                    self.target.join(name)
                }
                Action::Recycle => {
                    pairs.push((src, PathBuf::new()));
                    continue;
                }
                Action::New => unreachable!(),
            };
            if dst.try_exists()? {
                return Err(Error::new(
                    ErrorKind::AlreadyExists,
                    format!("Уже существует {}", dst.display()),
                ));
            }
            if meta.is_dir() {
                ensure_separate(&src, dst.parent().unwrap())?;
            }
            pairs.push((src, dst));
        }
        if self.action == Action::Recycle {
            trash::delete_all(pairs.iter().map(|(src, _)| src)).map_err(Error::other)?;
        } else if self.action == Action::Copy {
            copy_batch(&pairs)?;
        } else {
            for (src, dst) in &pairs {
                check(src)?;
                check(dst.parent().unwrap())?;
                if unsafe { MoveFileExW(wide(src).as_ptr(), wide(dst).as_ptr(), 0) } == 0 {
                    return Err(Error::last_os_error());
                }
            }
        }
        Ok(pairs.len())
    }
}

pub fn open_document(path: &Path) -> io::Result<()> {
    if !check(path)?.is_file() {
        return Err(bad("Нужен файл"));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "txt"
            | "log"
            | "md"
            | "pdf"
            | "csv"
            | "json"
            | "png"
            | "jpg"
            | "jpeg"
            | "bmp"
            | "gif"
            | "webp"
            | "mp3"
            | "mp4"
            | "wav"
            | "mkv"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "rtf"
    ) {
        return Err(bad(
            "Открытие этого типа отключено. Можно скопировать путь.",
        ));
    }
    let null = std::ptr::null();
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            wide(path).as_ptr(),
            null,
            null,
            SW_SHOWNORMAL,
        )
    };
    if code as isize <= 32 {
        return Err(bad("Windows не удалось открыть документ"));
    }
    Ok(())
}
pub fn recycle_folder() {
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            windows_sys::w!("shell:RecycleBinFolder"),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn drop_job(paths: &[PathBuf], target: PathBuf) -> io::Result<Job> {
    let source = paths
        .first()
        .and_then(|p| p.parent())
        .ok_or_else(|| bad("Нужны локальные файлы"))?
        .to_owned();
    let mut names = vec![];
    for path in paths {
        if path.parent() != Some(&source) {
            return Err(bad("Перетаскивайте объекты из одной папки"));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| bad("Неверное имя"))?;
        valid_name(name)?;
        names.push(name.to_owned());
    }
    Ok(Job {
        action: Action::Copy,
        source,
        target,
        names,
        input: String::new(),
    })
}
