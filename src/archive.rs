//! Virtual read-only ZIP directories. Never hand a virtual path to the Shell.
use crate::files::{self, Job};
use rf_core::{Entry, EntryKind};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

fn invalid() -> io::Error {
    io::Error::other("Небезопасный путь, ссылка, дубликат или превышен лимит ZIP")
}
pub fn zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
}
pub fn locate(path: &Path) -> Option<(&Path, &Path)> {
    path.ancestors()
        .filter(|p| zip(p))
        .find(|p| files::check(p).is_ok_and(|m| m.is_file()))
        .map(|p| (p, path.strip_prefix(p).unwrap()))
}

struct Index {
    reader: ZipArchive<File>,
    // Implicit parent folders are entries too.
    paths: BTreeMap<PathBuf, Option<(usize, u64)>>,
}
fn index(path: &Path) -> io::Result<Index> {
    if files::check(path)?.len() > 1024 * 1024 * 1024 {
        return Err(invalid());
    }
    let reader = ZipArchive::new(File::open(path)?)?;
    if reader.len() > 50_000 {
        return Err(invalid());
    }
    let mut paths = BTreeMap::new();
    let mut folded = HashSet::new();
    for i in 0..reader.len() {
        let member = reader.by_index_data(i)?;
        let name = member.name()?;
        if member.is_symlink() || name.contains('\\') || name.len() > 1024 {
            return Err(invalid());
        }
        let mut rel = PathBuf::new();
        let mut parts = name
            .strip_suffix('/')
            .unwrap_or(&name)
            .split('/')
            .peekable();
        while let Some(part) = parts.next() {
            files::valid_name(part)?;
            rel.push(part);
            let dir = parts.peek().is_some() || member.is_dir();
            if let Some(old) = paths.get(&rel) {
                if !dir || Option::is_some(old) {
                    return Err(invalid());
                }
                continue;
            }
            if paths.len() >= 75_000 || !folded.insert(rel.to_string_lossy().to_lowercase()) {
                return Err(invalid());
            }
            paths.insert(rel.clone(), (!dir).then_some((i, member.size())));
        }
    }
    Ok(Index { reader, paths })
}
pub fn list(path: &Path) -> io::Result<Vec<Entry>> {
    let (archive, folder) = locate(path).ok_or_else(invalid)?;
    let data = index(archive)?;
    if !folder.as_os_str().is_empty() && data.paths.get(folder) != Some(&None) {
        return Err(invalid());
    }
    let mut result = Vec::new();
    for (p, item) in data.paths {
        if p.parent() != Some(folder) {
            continue;
        }
        let name = p.file_name().unwrap().to_str().unwrap();
        let kind = if item.is_some() {
            EntryKind::File
        } else {
            EntryKind::Dir
        };
        result.push(Entry::new(name, kind, item.map_or(0, |(_, n)| n), 0, 0, 0));
    }
    Ok(result)
}
pub fn extract(job: &Job) -> io::Result<usize> {
    let (archive, folder) = locate(&job.source).ok_or_else(invalid)?;
    let mut data = index(archive)?;
    if !files::check(&job.target)?.is_dir() {
        return Err(invalid());
    }
    let mut wanted = HashSet::new();
    for name in &job.names {
        files::valid_name(name)?;
        if !data.paths.contains_key(&folder.join(name)) || job.target.join(name).try_exists()? {
            return Err(io::Error::other(
                "Объект отсутствует в ZIP или уже существует в папке назначения",
            ));
        }
        wanted.insert(name.as_str());
    }
    let mut remaining = 2 * 1024 * 1024 * 1024u64;
    let mut plan = Vec::new();
    for (p, item) in data.paths {
        let Ok(rel) = p.strip_prefix(folder) else {
            continue;
        };
        if !rel
            .iter()
            .next()
            .and_then(|s| s.to_str())
            .is_some_and(|n| wanted.contains(n))
        {
            continue;
        }
        if let Some((i, size)) = item {
            remaining = remaining.checked_sub(size).ok_or_else(invalid)?;
            if data.reader.by_index_data(i)?.encrypted() {
                return Err(io::Error::other("ZIP с паролем не поддерживается"));
            }
        }
        plan.push((job.target.join(rel), item));
    }
    // Preserve the download zone when extracting a marked archive.
    let mut ads = archive.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let zone = match File::open(ads) {
        Ok(stream) => {
            let mut bytes = Vec::new();
            stream.take(65537).read_to_end(&mut bytes)?;
            if bytes.len() > 65536 {
                return Err(invalid());
            }
            Some(bytes)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    for (dst, item) in plan {
        let parent = dst.parent().ok_or_else(invalid)?;
        files::check(parent)?;
        if let Some((i, size)) = item {
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            let mut entry = data.reader.by_index(i)?.take(size + 1);
            if io::copy(&mut entry, &mut temp)? != size {
                return Err(invalid());
            }
            if let Some(bytes) = &zone {
                let mut stream = temp.path().as_os_str().to_owned();
                stream.push(":Zone.Identifier");
                fs::write(stream, bytes)?;
            }
            temp.persist_noclobber(dst).map_err(|e| e.error)?;
        } else {
            fs::create_dir(dst)?;
        }
    }
    Ok(wanted.len())
}

pub enum Preview {
    Text(String),
    Image(eframe::egui::TextureHandle),
}
pub fn preview(path: &Path, ctx: &eframe::egui::Context) -> io::Result<Preview> {
    let (archive, rel) = locate(path).ok_or_else(invalid)?;
    let mut data = index(archive)?;
    let (i, size) = data.paths.get(rel).copied().flatten().ok_or_else(invalid)?;
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let picture = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp");
    let text = matches!(
        ext.as_str(),
        "txt" | "md" | "log" | "json" | "csv" | "ini" | "toml" | "xml" | "rs"
    );
    if !(picture && size <= 24 * 1024 * 1024 || text && size <= 256 * 1024) {
        return Err(io::Error::other(
            "Для открытия скопируйте файл из ZIP в обычную папку (Ctrl+C, Ctrl+V).",
        ));
    }
    let mut bytes = Vec::new();
    data.reader
        .by_index(i)?
        .take(size + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(invalid());
    }
    if picture {
        let (image, _) = crate::media::decode_bytes(bytes)?;
        Ok(Preview::Image(ctx.load_texture(
            "zip",
            image,
            Default::default(),
        )))
    } else {
        Ok(Preview::Text(String::from_utf8_lossy(&bytes).into_owned()))
    }
}
