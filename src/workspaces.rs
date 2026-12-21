use serde::{Deserialize, Serialize};
use std::{fs, io, path::{Path, PathBuf}};

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub struct Workspace {
    pub name: String,
    pub path: PathBuf,
}

pub fn read(directory: &Path) -> io::Result<Vec<Workspace>> {
    match fs::read(directory.join("workspaces.json")) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

// Rune, HTTP and stdio must lock the same stable file across atomic replacements.
pub fn update<T>(directory: &Path, edit: impl FnOnce(&mut Vec<Workspace>) -> T) -> io::Result<T> {
    let lock = fs::File::options().create(true).truncate(false).write(true)
        .open(directory.join("workspaces.lock"))?;
    lock.lock()?;
    let mut entries = read(directory)?;
    let before = entries.clone();
    let result = edit(&mut entries);
    if entries != before {
        let tmp = directory.join("workspaces.new");
        fs::write(&tmp, serde_json::to_vec(&entries)?)?;
        fs::rename(tmp, directory.join("workspaces.json"))?;
    }
    Ok(result)
}
