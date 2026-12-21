//! Lancer les tests et passer de leurs résultats au code.

use rsdev_core::{http, search, task, testing};

use super::*;

impl Workspace {
    /// Les tests du projet Cargo du fichier ouvert ; à défaut, de la racine ou du dernier projet testé.
    pub(crate) fn run_tests(&mut self, filter: Vec<String>, cx: &mut Context<Self>) {
        let active = self.active_path();
        let dir = self
            .root
            .as_ref()
            .and_then(|root| task::cargo_project(root, active.as_deref()))
            .or_else(|| self.last_tests_dir(cx));
        self.run_tests_in(dir, filter, cx);
    }

    /// Relance depuis le panneau Tests : dans le projet dont il montre les résultats.
    pub(super) fn rerun_tests(&mut self, filter: Vec<String>, cx: &mut Context<Self>) {
        let dir = self.last_tests_dir(cx);
        self.run_tests_in(dir, filter, cx);
    }

    fn last_tests_dir(&self, cx: &Context<Self>) -> Option<PathBuf> {
        let dir = self.tests.read(cx).dir();
        let inside = self.root.as_ref().is_some_and(|r| dir.starts_with(r));
        (inside && dir.join("Cargo.toml").is_file()).then(|| dir.to_path_buf())
    }

    fn run_tests_in(&mut self, dir: Option<PathBuf>, filter: Vec<String>, cx: &mut Context<Self>) {
        let Some(dir) = dir else {
            return self.report(
                "Les tests demandent un projet Cargo (ouvrez un de ses fichiers)",
                cx,
            );
        };
        if self.save_all(cx) {
            self.commit = None;
            self.panel = Some(Panel::Tests);
            self.tests
                .update(cx, |tests, cx| tests.run_in(dir, &filter, cx));
            cx.notify();
        }
    }

    /// Envoie la requête du fichier `.http` sous le curseur.
    pub(super) fn send_request(&mut self, cx: &mut Context<Self>) {
        let request = self
            .tabs
            .get(self.active)
            .filter(|tab| {
                tab.document
                    .path()
                    .extension()
                    .is_some_and(|e| e == "http" || e == "rest")
            })
            .map(|tab| {
                let editor = tab.editor.read(cx);
                let line = editor.cursor_position().line as usize;
                http::request_at(&editor.value(), line)
            });
        match request {
            Some(Ok(request)) => self.run_task(request.task(), cx),
            Some(Err(error)) => self.report(error, cx),
            None => self.report("Ouvrez un fichier .http pour envoyer une requête", cx),
        }
    }

    /// Lance seul le test où se trouve le curseur : Rust dans le panneau Tests, les autres langages (Python, Go,
    /// JavaScript, TypeScript, Java) avec l'outil du projet dans le panneau Exécution.
    pub(super) fn run_test_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return self.report("Ouvrez le fichier du test", cx);
        };
        let path = tab.document.path().to_path_buf();
        let (text, line) = {
            let editor = tab.editor.read(cx);
            (
                editor.value().to_string(),
                editor.cursor_position().line as usize,
            )
        };
        if path.extension().is_some_and(|e| e == "rs") {
            return match testing::test_at(&text, line).map(str::to_owned) {
                Some(name) => self.run_tests(vec![name], cx),
                None => self.report("Placez le curseur dans une fonction #[test]", cx),
            };
        }
        // L'outil et sa configuration sont ceux du projet du fichier, qui peut être un sous-dossier.
        let task = self.root.as_ref().and_then(|root| {
            let dir = task::language_project(root, &path);
            let mut found = testing::single(&dir, &path, &text, line)?;
            found.dir = (dir != *root).then_some(dir);
            Some(found)
        });
        match task {
            Some(task) => self.run_task(task, cx),
            None => self.report(
                "Placez le curseur dans un test (Rust, Python, Go, JavaScript, TypeScript ou Java)",
                cx,
            ),
        }
    }

    /// Ouvre la définition de la fonction d'un test, cherchée dans le projet.
    pub(super) fn find_test(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.last_tests_dir(cx).or_else(|| self.root.clone()) else {
            return;
        };
        let needle = format!("fn {name}(");
        let found = search::grep(&root, &needle, 1).into_iter().next();
        if let Some(found) = found {
            self.open_at(found.path, Some((found.line, found.column + 3)), window, cx);
        }
    }
}
