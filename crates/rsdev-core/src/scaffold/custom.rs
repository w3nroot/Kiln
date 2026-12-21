//! Les modèles du projet : chaque dossier de `.kiln/templates/` se recopie, avec le nom saisi à la place de
//! `{{kebab}}`, `{{pascal}}`, `{{camel}}` et `{{snake}}`, dans les noms de fichiers comme dans leur texte.

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{Name, Plan, named, unused};

const TEMPLATES: &str = ".kiln/templates";

/// Les modèles du projet, par ordre alphabétique.
pub fn custom_templates(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(root.join(TEMPLATES))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    found.sort();
    found
}

fn fill(text: &str, name: &Name) -> String {
    text.replace("{{kebab}}", &name.kebab())
        .replace("{{pascal}}", &name.pascal())
        .replace("{{camel}}", &name.camel())
        .replace("{{snake}}", &name.snake())
}

/// Les fichiers d'un modèle. Les liens symboliques sont ignorés : un modèle ne lit que son dossier.
fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files(&entry.path(), found),
            Ok(kind) if kind.is_file() && entry.file_name() != ".DS_Store" => {
                found.push(entry.path())
            }
            _ => {}
        }
    }
}

/// Prépare la copie du modèle `template` dans `dir` sous le nom `input`.
pub fn custom_plan(root: &Path, template: &str, dir: &Path, input: &str) -> Result<Plan, String> {
    let source = root.join(TEMPLATES).join(template);
    let (dir, raw) = named(dir, input, false)?;
    let name = Name::new(&raw);
    let mut found = Vec::new();
    files(&source, &mut found);
    if found.is_empty() {
        return Err(format!("Le modèle « {template} » est vide"));
    }
    let mut plan = Plan::default();
    for file in found {
        let relative = file.strip_prefix(&source).map_err(|e| e.to_string())?;
        let shown = relative.display().to_string();
        let text = fs::read_to_string(&file).map_err(|e| format!("{template}/{shown} : {e}"))?;
        plan.file(dir.join(fill(&shown, &name)), fill(&text, &name));
    }
    unused(plan, root)
}
