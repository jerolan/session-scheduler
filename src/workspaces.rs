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

pub enum Change {
    Added(Workspace),
    Existing(Workspace),
    Removed(Workspace),
    Missing,
}

pub fn register(directory: &Path, path: &Path, name: Option<String>) -> io::Result<(Vec<Workspace>, Change)> {
    let folder = path.is_absolute().then(|| path.canonicalize().ok()).flatten()
        .filter(|folder| folder.is_dir()).ok_or(io::ErrorKind::InvalidInput)?;
    update(directory, |entries| {
        if let Some(entry) = entries.iter().find(|entry| entry.path == folder) {
            return Change::Existing(entry.clone());
        }
        let name = name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
            folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned()
        });
        let entry = Workspace { name, path: folder };
        entries.push(entry.clone());
        Change::Added(entry)
    })
}

// Use the listed path even when the folder no longer exists.
pub fn remove(directory: &Path, path: &Path) -> io::Result<(Vec<Workspace>, Change)> {
    if !path.is_absolute() { return Err(io::ErrorKind::InvalidInput.into()); }
    update(directory, |entries| {
        match entries.iter().position(|entry| entry.path == path) {
            Some(index) => Change::Removed(entries.remove(index)),
            None => Change::Missing,
        }
    })
}

// Rune, HTTP and stdio must lock the same stable file across atomic replacements.
fn update(directory: &Path, edit: impl FnOnce(&mut Vec<Workspace>) -> Change) -> io::Result<(Vec<Workspace>, Change)> {
    let state = StateFiles::open(directory.to_owned())?;
    let lock = fs::File::options().create(true).truncate(false).write(true)
        .open(directory.join("workspaces.lock"))?;
    lock.lock()?;
    let mut entries = load(&state)?;
    let result = edit(&mut entries);
    if matches!(result, Change::Added(_) | Change::Removed(_)) {
        state.replace(StateFile::Workspaces, |file| {
            Ok(serde_json::to_writer(file, &entries)?)
        })?;
    }
    Ok((entries, result))
}
