use crate::state_files::{StateFile, StateFiles};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::{Path, PathBuf}};

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub struct Workspace {
    pub name: String,
    pub path: PathBuf,
}

pub fn read(directory: &Path) -> io::Result<Vec<Workspace>> {
    if !directory.try_exists()? { return Ok(Vec::new()); }
    load(&StateFiles::open(directory.to_owned())?)
}

fn load(state: &StateFiles) -> io::Result<Vec<Workspace>> {
    match state.read(StateFile::Workspaces)? {
        Some(file) => Ok(serde_json::from_reader(file)?),
        None => Ok(Vec::new()),
    }
}

// Rune, HTTP and stdio must lock the same stable file across atomic replacements.
pub fn update<T>(directory: &Path, edit: impl FnOnce(&mut Vec<Workspace>) -> T) -> io::Result<T> {
    let state = StateFiles::open(directory.to_owned())?;
    let lock = fs::File::options().create(true).truncate(false).write(true)
        .open(directory.join("workspaces.lock"))?;
    lock.lock()?;
    let mut entries = load(&state)?;
    let before = entries.clone();
    let result = edit(&mut entries);
    if entries != before {
        state.replace(StateFile::Workspaces, |file| {
            Ok(serde_json::to_writer(file, &entries)?)
        })?;
    }
    Ok(result)
}
