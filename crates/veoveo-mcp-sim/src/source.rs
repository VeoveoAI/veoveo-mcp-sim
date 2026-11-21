use axionomy_engine::source::{Diagnostic, SourceFile, SourceFiles};
use std::{fs, io, path::Path};

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Diagnostic(#[from] Diagnostic),
    #[error("package source contains a symlink, special file or non-UTF-8 path")]
    UnsupportedFile,
}

/// Reads only the admitted native mission subtree; unknown source paths are errors.
pub fn read(root: &Path) -> Result<SourceFiles, SourceError> {
    if !fs::symlink_metadata(root)?.file_type().is_dir() {
        return Err(SourceError::UnsupportedFile);
    }
    let mut files = SourceFiles::new();
    visit(root, root, &mut files)?;
    Ok(files)
}

fn visit(root: &Path, directory: &Path, files: &mut SourceFiles) -> Result<(), SourceError> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            visit(root, &entry.path(), files)?;
        } else if kind.is_file() {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map_err(|_| SourceError::UnsupportedFile)?
                .to_str()
                .ok_or(SourceError::UnsupportedFile)?;
            let file: SourceFile = relative.parse()?;
            files.insert(file, fs::read_to_string(path)?);
        } else {
            return Err(SourceError::UnsupportedFile);
        }
    }
    Ok(())
}
