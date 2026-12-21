//! Les fichiers qui vont ensemble : un composant, son gabarit, son style et son test.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// Le nom sans extension ni marque de test : `a.component.spec.ts` donne `a.component`.
fn key(path: &Path) -> Option<&str> {
    let stem = path.file_stem()?.to_str()?;
    let marked = [".spec", ".test", ".stories"];
    Some(
        marked
            .iter()
            .find_map(|m| stem.strip_suffix(m))
            .unwrap_or(stem),
    )
}

/// Maven et Gradle rangent le test d'une classe dans un dossier jumeau.
fn java_twin(path: &Path) -> Option<PathBuf> {
    let text = crate::platform::slashed(path);
    let text = text.strip_suffix(".java")?;
    let twin = if text.contains("/src/main/java/") {
        format!(
            "{}Test.java",
            text.replace("/src/main/java/", "/src/test/java/")
        )
    } else if text.contains("/src/test/java/") {
        let class = text.strip_suffix("Test")?;
        format!(
            "{}.java",
            class.replace("/src/test/java/", "/src/main/java/")
        )
    } else {
        return None;
    };
    Some(twin.into())
}

/// Le fichier lié qui suit `path` dans l'ordre des noms, en revenant au premier.
pub fn next(path: &Path) -> Option<PathBuf> {
    if let Some(twin) = java_twin(path).filter(|t| t.is_file()) {
        return Some(twin);
    }
    let wanted = key(path)?;
    let mut family: Vec<PathBuf> = fs::read_dir(path.parent()?)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && key(p) == Some(wanted))
        .collect();
    family.sort();
    let here = family.iter().position(|p| p == path)?;
    let next = family.swap_remove((here + 1) % family.len());
    (next != path).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_component_cycles_through_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "").unwrap();
            path
        };
        let html = file("a.component.html");
        let spec = file("a.component.spec.ts");
        let ts = file("a.component.ts");
        file("autre.ts");
        assert_eq!(next(&html).unwrap(), spec);
        assert_eq!(next(&spec).unwrap(), ts);
        assert_eq!(next(&ts).unwrap(), html);
        assert_eq!(next(&dir.path().join("autre.ts")), None);
        let class = file("src/main/java/x/A.java");
        let test = file("src/test/java/x/ATest.java");
        assert_eq!(next(&class).unwrap(), test);
        assert_eq!(next(&test).unwrap(), class);
    }
}
