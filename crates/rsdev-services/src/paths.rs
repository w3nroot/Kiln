use std::path::{Path, PathBuf};

/// Surcharge le dossier de config (tests, CLI `--config-dir`, plusieurs profils).
pub const CONFIG_DIR_ENV: &str = "RSDEV_CONFIG_DIR";
pub const CONFIG_FILE_NAME: &str = "apps.json";

fn project_dir(qualifier: &str, organization: &str, name: &str) -> Option<PathBuf> {
    directories::ProjectDirs::from(qualifier, organization, name)
        .map(|dirs| dirs.config_dir().to_path_buf())
}

pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let dir = project_dir("", "", "RSDev")?;
    // La liste tenue par Switchboard, que RSDev remplace.
    if let Some(former) = project_dir("com", "skolln", "switchboard") {
        adopt(&former, &dir);
    }
    Some(dir)
}

/// Copie la liste d'applications de `former` si `dir` n'en a pas encore. L'original reste en place.
fn adopt(former: &Path, dir: &Path) {
    let (source, target) = (former.join(CONFIG_FILE_NAME), dir.join(CONFIG_FILE_NAME));
    if target.exists() || !source.is_file() {
        return;
    }
    let copied = std::fs::create_dir_all(dir).and_then(|()| std::fs::copy(&source, &target));
    if let Err(error) = copied {
        eprintln!("rsdev: could not import {}: {error}", source.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adopts_the_former_list_once() {
        let root = tempfile::tempdir().unwrap();
        let (former, dir) = (root.path().join("former"), root.path().join("new"));
        adopt(&former, &dir);
        assert!(!dir.exists());
        std::fs::create_dir(&former).unwrap();
        std::fs::write(former.join(CONFIG_FILE_NAME), "old").unwrap();
        adopt(&former, &dir);
        std::fs::write(former.join(CONFIG_FILE_NAME), "newer").unwrap();
        adopt(&former, &dir);
        assert_eq!(
            std::fs::read_to_string(dir.join(CONFIG_FILE_NAME)).unwrap(),
            "old"
        );
    }
}
