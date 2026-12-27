//! Session-only inverse operations. Never undo by permanently removing data.
use crate::files::{self, Action, Job};
use std::{
    collections::{BTreeMap, HashSet},
    io,
    os::windows::fs::MetadataExt,
    path::PathBuf,
};
use trash::{TrashItem, os_limited};
type Stamp = (u64, u64, u64, u32);
type Tree = BTreeMap<PathBuf, Stamp>;
fn snapshot(paths: Vec<PathBuf>) -> io::Result<Tree> {
    let mut todo = paths;
    let mut tree = Tree::new();
    while let Some(p) = todo.pop() {
        let m = files::check(&p)?;
        if m.is_dir() {
            for c in std::fs::read_dir(&p)? {
                todo.push(c?.path());
            }
        }
        tree.insert(
            p,
            (
                m.creation_time(),
                m.last_write_time(),
                m.len(),
                m.file_attributes(),
            ),
        );
        if tree.len() > 100_000 {
            return Err(io::Error::other("Слишком много объектов для истории"));
        }
    }
    Ok(tree)
}
fn changed() -> io::Error {
    io::Error::other("Содержимое или путь изменились. Отмена операции остановлена")
}
pub enum Step {
    Apply(Job, Tree),
    Restore(Vec<TrashItem>),
}
#[derive(Default)]
pub struct History {
    pub undo: Vec<Step>,
    pub redo: Vec<Step>,
}
pub struct Completed(pub usize, pub Option<Step>);
fn inverse(job: Job) -> io::Result<Step> {
    let paths = job.names.iter().map(|n| job.source.join(n)).collect();
    Ok(Step::Apply(job, snapshot(paths)?))
}
pub fn execute(job: Job) -> io::Result<Completed> {
    let before = if job.action == Action::Recycle {
        os_limited::list()
            .ok()
            .map(|items| items.into_iter().map(|x| x.id).collect::<HashSet<_>>())
    } else {
        None
    };
    let n = job.run()?;
    let mut rev = job.clone();
    match job.action {
        Action::Recycle => {
            let restore = before.and_then(|before| {
                let mut expected: HashSet<_> =
                    job.names.iter().map(|n| job.source.join(n)).collect();
                let mut items = Vec::new();
                for item in os_limited::list().ok()? {
                    if !before.contains(&item.id) && expected.remove(&item.original_path()) {
                        items.push(item)
                    }
                }
                expected.is_empty().then_some(Step::Restore(items))
            });
            return Ok(Completed(n, restore));
        }
        Action::New => {
            rev.action = Action::Recycle;
            rev.names = vec![job.input];
        }
        Action::Copy => {
            rev.action = Action::Recycle;
            rev.source = job.target;
        }
        Action::Rename => {
            rev.names = vec![job.input];
            rev.input = job.names[0].clone();
        }
        Action::Move => {
            rev.source = job.target;
            rev.target = job.source;
        }
    }
    Ok(Completed(n, inverse(rev).ok()))
}
impl Step {
    pub fn perform(self) -> io::Result<Completed> {
        match self {
            Self::Apply(job, tree) => {
                if snapshot(job.names.iter().map(|n| job.source.join(n)).collect())? != tree {
                    return Err(changed());
                }
                execute(job)
            }
            Self::Restore(items) => {
                let first = items.first().ok_or_else(changed)?;
                let source = first.original_parent.clone();
                files::check(&source)?;
                let mut names = vec![];
                let current: HashSet<_> = os_limited::list()
                    .map_err(io::Error::other)?
                    .into_iter()
                    .map(|x| (x.id.clone(), x.original_path()))
                    .collect();
                for item in &items {
                    let path = item.original_path();
                    if item.original_parent != source
                        || path.try_exists()?
                        || !current.contains(&(item.id.clone(), path))
                    {
                        return Err(changed());
                    }
                    let name = item.name.to_str().ok_or_else(changed)?;
                    files::valid_name(name)?;
                    names.push(name.to_owned());
                }
                os_limited::restore_all(items).map_err(io::Error::other)?;
                Ok(Completed(
                    names.len(),
                    inverse(Job {
                        action: Action::Recycle,
                        source,
                        target: PathBuf::new(),
                        names,
                        input: String::new(),
                    })
                    .ok(),
                ))
            }
        }
    }
}
