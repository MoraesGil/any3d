use crate::Result;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn write(path: &Path, f: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or("missing output file name")?;
    // Reject existing outputs early. The final hard link also protects against races.
    match path.symlink_metadata() {
        Ok(_) => return Err("output already exists".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    // The temporary name must be distinct even on a case-insensitive filesystem.
    let prefix = if name.as_encoded_bytes().starts_with(b".") {
        "_"
    } else {
        "."
    };
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    for _ in 0..128 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!("{prefix}any3d-{}-{nonce}.tmp", std::process::id()));
        let mut file = match options.open(&tmp) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        };
        let tmp = Temporary(tmp);
        f(&mut file)?;
        file.sync_all()?;
        drop(file);
        fs::hard_link(&tmp.0, path)?;
        return Ok(());
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "cannot reserve a temporary output file",
    )
    .into())
}
