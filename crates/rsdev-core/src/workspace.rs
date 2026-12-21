use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

/// Une entrée d'un dossier du projet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

const HIDDEN: [&str; 2] = [".git", ".DS_Store"];

/// Le contenu d'un dossier (un seul niveau) : dossiers d'abord, puis par nom sans tenir compte de la casse.
pub fn list_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if HIDDEN.contains(&name.as_str()) {
            continue;
        }
        let path = entry.path();
        let is_dir = path.is_dir();
        entries.push(Entry { path, name, is_dir });
    }
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    Ok(entries)
}

/// Le chemin d'un nom saisi, s'il reste dans le projet et ne prend la place de rien.
fn free_path(root: &Path, name: &str) -> io::Result<PathBuf> {
    let relative = Path::new(name);
    let refuse = |kind, message: &str| Err(io::Error::new(kind, message.to_owned()));
    if relative.components().next().is_none()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return refuse(io::ErrorKind::InvalidInput, "nom relatif au projet attendu");
    }
    let path = root.join(relative);
    // Un lien symbolique du projet ne doit pas mener ailleurs.
    if let Some(parent) = path.ancestors().skip(1).find(|p| p.exists())
        && !parent.canonicalize()?.starts_with(root.canonicalize()?)
    {
        return refuse(
            io::ErrorKind::InvalidInput,
            "ce dossier mène hors du projet",
        );
    }
    if path.symlink_metadata().is_ok() {
        return refuse(io::ErrorKind::AlreadyExists, "ce nom existe déjà");
    }
    Ok(path)
}

/// Crée un fichier vide, ou un dossier si le nom finit par `/`, avec les dossiers manquants.
pub fn create(root: &Path, name: &str) -> io::Result<PathBuf> {
    let path = free_path(root, name)?;
    if name.ends_with('/') {
        fs::create_dir_all(&path)?;
    } else {
        fs::create_dir_all(path.parent().unwrap_or(root))?;
        fs::File::create_new(&path)?;
    }
    Ok(path)
}

/// Renomme ou déplace un fichier dans le projet, sans rien écraser.
pub fn rename(root: &Path, from: &Path, name: &str) -> io::Result<PathBuf> {
    let to = free_path(root, name)?;
    fs::create_dir_all(to.parent().unwrap_or(root))?;
    fs::rename(from, &to)?;
    Ok(to)
}

/// Met un fichier ou un dossier du projet à la corbeille, d'où il peut être repris.
pub fn discard(root: &Path, path: &Path) -> std::io::Result<()> {
    let inside = path.starts_with(root)
        && path != root
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir));
    if !inside {
        return Err(std::io::Error::other("hors du projet"));
    }
    #[allow(unused_mut)]
    let mut trash = trash::TrashContext::default();
    // Sans cela, macOS passe par le Finder et demande une autorisation d'automatisation.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(
        &mut trash,
        trash::macos::DeleteMethod::NsFileManager,
    );
    trash.delete(path).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_come_first_and_git_is_hidden() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join("b.txt"), "").unwrap();
        fs::write(dir.path().join("A.txt"), "").unwrap();
        let names: Vec<_> = list_dir(dir.path())
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["src", "A.txt", "b.txt"]);
    }

    #[test]
    fn creating_and_renaming_never_overwrite_nor_leave_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = create(root, "src/a.rs").unwrap();
        fs::write(&a, "a").unwrap();
        assert!(create(root, "src/a.rs").is_err());
        assert!(create(root, "../dehors").is_err());
        assert!(create(root, "/tmp/dehors").is_err());
        assert!(create(root, "").is_err());
        assert!(create(root, "vide/").unwrap().is_dir());
        create(root, "b.rs").unwrap();
        assert!(rename(root, &a, "b.rs").is_err());
        let moved = rename(root, &a, "lib/c.rs").unwrap();
        assert_eq!(fs::read_to_string(moved).unwrap(), "a");
        assert!(!a.exists());
    }

    #[test]
    fn nothing_outside_the_project_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projet");
        std::fs::create_dir(&root).unwrap();
        for path in [
            root.clone(),
            root.join("../voisin"),
            dir.path().to_path_buf(),
        ] {
            assert!(super::discard(&root, &path).is_err(), "{}", path.display());
        }
    }
}
