//! L'arbre du projet : un dossier n'est lu que lorsqu'il est déplié.

use std::{collections::HashSet, path::Path};

use gpui_kit::{SharedString, component::tree::TreeItem};
use rsdev_core::workspace::list_dir;

/// Les éléments de `dir`, avec le contenu des seuls dossiers de `expanded`. L'identifiant est le chemin.
pub fn items(dir: &Path, expanded: &HashSet<SharedString>) -> Vec<TreeItem> {
    list_dir(dir)
        .unwrap_or_default()
        .into_iter()
        // Un chemin non UTF-8 ne peut pas servir d'identifiant : il n'est pas affiché.
        .filter_map(|entry| {
            let id = SharedString::from(entry.path.to_str()?.to_owned());
            let mut item = TreeItem::new(id.clone(), entry.name);
            if entry.is_dir {
                let open = expanded.contains(&id);
                item = item.folder(true).expanded(open);
                if open {
                    item = item.children(items(&entry.path, expanded));
                }
            }
            Some(item)
        })
        .collect()
}
