//! Changer de branche.

use super::*;

impl Workspace {
    pub(super) fn choose_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez d'abord un dossier (⌘O)", cx);
        };
        if self.git.branch.is_empty() {
            return self.report("Ce dossier n'est pas un dépôt Git", cx);
        }
        self.show_palette(Palette::branches, git::branches(&root), window, cx);
    }

    pub(super) fn switch_branch(
        &mut self,
        branch: &str,
        create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        // Un onglet non enregistré écraserait ensuite la version de l'autre branche.
        if self.tabs.iter().any(|t| t.modified) {
            return self.report("Enregistrez (⌥⌘S) avant de changer de branche", cx);
        }
        if let Err(error) = git::switch(&root, branch, create) {
            return self.report(format!("Git : {error}"), cx);
        }
        // Les fichiers absents de cette branche ne restent pas ouverts.
        while let Some(ix) = self.tabs.iter().position(|t| !t.document.path().exists()) {
            self.close(ix, window, cx);
        }
        self.refresh_from_disk(window, cx);
        self.report(format!("Sur la branche {branch}"), cx);
    }
}
