use std::{
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Au-delà, le fichier n'est pas ouvert : l'éditeur garde tout le texte en mémoire.
const MAX_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    TooLarge,
    NotText,
    /// Le fichier a changé sur le disque depuis sa lecture.
    Conflict,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::TooLarge => f.write_str("fichier de plus de 10 Mo"),
            Self::NotText => f.write_str("fichier binaire ou non UTF-8"),
            Self::Conflict => f.write_str("le fichier a changé sur le disque"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Un fichier ouvert, avec le texte tel qu'il est sur le disque.
#[derive(Debug)]
pub struct Document {
    path: PathBuf,
    saved: String,
}

impl Document {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let meta = fs::metadata(path)?;
        if !meta.is_file() {
            return Err(Error::NotText);
        }
        if meta.len() > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let saved = String::from_utf8(fs::read(path)?).map_err(|_| Error::NotText)?;
        if saved.contains('\0') {
            return Err(Error::NotText);
        }
        Ok(Self {
            path: path.to_path_buf(),
            saved,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    pub fn saved_text(&self) -> &str {
        &self.saved
    }

    pub fn is_modified(&self, text: &str) -> bool {
        text != self.saved
    }

    /// Relit le fichier. Vrai si son contenu a changé depuis la dernière lecture ou écriture.
    pub fn reload(&mut self) -> Result<bool, Error> {
        let fresh = Self::open(&self.path)?;
        let changed = fresh.saved != self.saved;
        self.saved = fresh.saved;
        Ok(changed)
    }

    /// Écrit `text` par remplacement atomique. `force` écrase un fichier modifié ailleurs.
    pub fn save(&mut self, text: &str, force: bool) -> Result<(), Error> {
        // Un lien symbolique doit rester un lien : on écrit sa cible.
        let target = fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        if !force && fs::read(&target).is_ok_and(|disk| disk != self.saved.as_bytes()) {
            return Err(Error::Conflict);
        }
        let dir = target.parent().unwrap_or(Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(text.as_bytes())?;
        if let Ok(meta) = fs::metadata(&target) {
            tmp.as_file().set_permissions(meta.permissions())?;
        }
        tmp.as_file().sync_all()?;
        tmp.persist(&target).map_err(|e| e.error)?;
        self.saved = text.to_owned();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(content: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        fs::write(&path, content).unwrap();
        (dir, path)
    }

    #[test]
    fn saves_and_tracks_modifications() {
        let (_dir, path) = file(b"un");
        let mut doc = Document::open(&path).unwrap();
        assert!(!doc.is_modified("un"));
        assert!(doc.is_modified("deux"));
        doc.save("deux", false).unwrap();
        assert!(!doc.is_modified("deux"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "deux");
    }

    #[test]
    fn does_not_overwrite_an_external_change_unless_forced() {
        let (_dir, path) = file(b"un");
        let mut doc = Document::open(&path).unwrap();
        fs::write(&path, "ailleurs").unwrap();
        assert!(matches!(doc.save("moi", false), Err(Error::Conflict)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "ailleurs");
        doc.save("moi", true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "moi");
    }

    #[test]
    fn reload_picks_up_external_changes() {
        let (_dir, path) = file(b"un");
        let mut doc = Document::open(&path).unwrap();
        assert!(!doc.reload().unwrap());
        fs::write(&path, "deux").unwrap();
        assert!(doc.reload().unwrap());
        assert_eq!(doc.saved_text(), "deux");
    }

    #[test]
    fn rejects_binary_files() {
        let (_dir, path) = file(&[0, 159, 146, 150]);
        assert!(matches!(Document::open(&path), Err(Error::NotText)));
    }

    #[cfg(unix)]
    #[test]
    fn keeps_permissions_and_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (dir, path) = file(b"un");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.path().join("lien");
        symlink(&path, &link).unwrap();
        Document::open(&link).unwrap().save("deux", false).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
}
