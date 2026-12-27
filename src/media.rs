use crate::{files, model};
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rf_core::Entry;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
};

pub fn supported(e: &Entry) -> bool {
    !e.is_dir()
        && !e.is_symlink()
        && !e.is_cloud_placeholder()
        && matches!(e.ext.as_ref(), "jpg" | "jpeg" | "png" | "webp")
}
pub struct Photo {
    pub texture: TextureHandle,
    pub info: String,
}
type Key = (PathBuf, i64, u64);
type Decoded = (ColorImage, String);
#[derive(Default)]
pub struct Cache {
    ready: HashMap<Key, Option<Photo>>,
    tasks: HashMap<Key, Receiver<Result<Decoded, String>>>,
    queue: std::collections::VecDeque<Key>,
}
impl Cache {
    pub fn poll(&mut self, ctx: &Context) {
        self.tasks.retain(|key, rx| {
            let value = match rx.try_recv() {
                Ok(Ok((rgba, info))) => Some(Photo {
                    texture: ctx.load_texture("thumbnail", rgba, TextureOptions::LINEAR),
                    info,
                }),
                Err(std::sync::mpsc::TryRecvError::Empty) => return true,
                _ => None,
            };
            while self.queue.len() >= 160 {
                if let Some(first) = self.queue.pop_front() {
                    self.ready.remove(&first);
                }
            }
            self.queue.push_back(key.clone());
            self.ready.insert(key.clone(), value);
            false
        });
    }
    pub fn get(&mut self, ctx: &Context, dir: &Path, e: &Entry) -> Option<&Photo> {
        if !supported(e) {
            return None;
        }
        let key = (dir.join(e.name.as_ref()), e.modified_ms, e.size);
        if !self.ready.contains_key(&key) && self.tasks.len() < 3 && !self.tasks.contains_key(&key)
        {
            let path = key.0.clone();
            self.tasks
                .insert(key.clone(), model::run(ctx, move || decode(&path)));
        }
        self.ready.get(&key)?.as_ref()
    }
}

pub fn decode(path: &Path) -> io::Result<Decoded> {
    const LIMIT: u64 = 24 * 1024 * 1024;
    let m = files::check(path)?;
    if !m.is_file() || m.len() > LIMIT {
        return Err(io::Error::other("Файл больше 24 МБ"));
    }
    let mut buffer = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut buffer)?;
    if buffer.len() as u64 > LIMIT {
        return Err(io::Error::other("Превышен размер файла"));
    }
    let mut reader = image::ImageReader::new(io::Cursor::new(buffer)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    use image::ImageDecoder;
    let mut decoder = reader.into_decoder().map_err(io::Error::other)?;
    if decoder.total_bytes() > 96 * 1024 * 1024 {
        return Err(io::Error::other("Слишком большой кадр"));
    }
    let bits = decoder.color_type().bits_per_pixel();
    let rotation = decoder.orientation().ok();
    let mut src = image::DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
    if let Some(rotation) = rotation {
        src.apply_orientation(rotation);
    }
    let info = format!("{} × {} · {} бит", src.width(), src.height(), bits);
    let small = src.thumbnail(420, 340).to_rgba8();
    Ok((
        ColorImage::from_rgba_unmultiplied(
            [small.width() as usize, small.height() as usize],
            small.as_raw(),
        ),
        info,
    ))
}

pub fn hash(path: &Path) -> io::Result<String> {
    if !files::check(path)?.is_file() {
        return Err(io::Error::other("Нужен файл"));
    }
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub fn folder_size(path: &Path) -> io::Result<String> {
    let mut total = 0u64;
    let mut todo = vec![path.to_owned()];
    while let Some(dir) = todo.pop() {
        for e in files::list(&dir)? {
            if e.is_symlink() {
                continue;
            }
            if e.is_dir() {
                todo.push(dir.join(e.name.as_ref()));
            } else {
                total = total.saturating_add(e.size);
            }
        }
    }
    Ok(rf_core::format::size(total))
}

pub fn benchmark() -> io::Result<[f64; 4]> {
    use std::{fs, hint::black_box, time::Instant};
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input");
    let dst = temp.path().join("output");
    fs::create_dir(&src)?;
    fs::create_dir(&dst)?;
    let names: Vec<_> = (0..1000).map(|i| format!("file{i}.txt")).collect();
    for n in &names {
        fs::write(src.join(n), [0x59; 1024])?;
    }
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.;
    let start = Instant::now();
    let mut listing = files::list(&src)?;
    let first = ms(start);
    let sort = rf_core::SortSpec::default();
    let start = Instant::now();
    listing.sort_by(|a, b| sort.compare(a, b));
    black_box(&listing);
    let second = ms(start);
    let photo = temp.path().join("sample.png");
    image::RgbImage::from_fn(800, 450, |x, y| image::Rgb([x as u8, y as u8, 128]))
        .save(&photo)
        .map_err(io::Error::other)?;
    let start = Instant::now();
    for _ in 0..20 {
        black_box(decode(&photo)?);
    }
    let third = ms(start);
    let job = files::Job {
        action: files::Action::Copy,
        source: src,
        target: dst,
        names: names[..100].to_vec(),
        input: String::new(),
    };
    let start = Instant::now();
    job.run()?;
    let fourth = ms(start);
    temp.close()?;
    Ok([first, second, third, fourth])
}
