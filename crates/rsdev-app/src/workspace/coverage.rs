//! La couverture de code : lancer les tests avec mesure, et teinter dans la marge ce qu'ils ont exécuté ou non.

use rsdev_core::coverage;

use super::*;

/// Les lignes teintées d'un onglet : vertes si les tests les exécutent, rouges sinon. Relues à chaque image.
#[derive(Default)]
pub(super) struct CoverageGutter {
    covered: std::cell::RefCell<std::collections::BTreeSet<usize>>,
    missed: std::cell::RefCell<std::collections::BTreeSet<usize>>,
}

impl CoverageGutter {
    /// Les numéros sont ceux de la couverture, à partir de 1.
    pub(super) fn set(&self, covered: &[u32], missed: &[u32]) {
        *self.covered.borrow_mut() = covered.iter().map(|&l| l as usize - 1).collect();
        *self.missed.borrow_mut() = missed.iter().map(|&l| l as usize - 1).collect();
    }
}

impl gpui_kit::component::input::LineDecorationProvider for CoverageGutter {
    fn line_decorations(
        &self,
        rows: std::ops::Range<usize>,
        cx: &App,
    ) -> Vec<gpui_kit::component::input::LineDecoration> {
        let theme = cx.theme();
        let (hit, miss) = (theme.success.opacity(0.14), theme.danger.opacity(0.22));
        let paint = |set: &std::collections::BTreeSet<usize>, color: Hsla| {
            set.range(rows.clone())
                .map(|&row| {
                    gpui_kit::component::input::LineDecoration::new(row).with_background(color)
                })
                .collect::<Vec<_>>()
        };
        let mut all = paint(&self.covered.borrow(), hit);
        all.extend(paint(&self.missed.borrow(), miss));
        all
    }
}

impl Workspace {
    /// Teinte les lignes de chaque onglet ouvert d'après la dernière mesure.
    pub(super) fn apply_coverage(&mut self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            let (covered, missed) = self
                .coverage
                .get(tab.document.path())
                .map(|file| file.split())
                .unwrap_or_default();
            tab.coverage.set(&covered, &missed);
        }
        cx.notify();
    }

    /// Lance les tests du projet avec la couverture, hors du fil de l'interface, puis teinte les fichiers ouverts.
    pub(super) fn run_coverage(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.report("Ouvrez un projet pour mesurer la couverture", cx);
        };
        // Le projet du fichier ouvert ; sans fichier qui en désigne un, la racine ou son unique projet Cargo.
        let active = self.active_path();
        let root = match &active {
            Some(file) if file.extension().is_some_and(|e| e != "rs") => {
                rsdev_core::task::language_project(&root, file)
            }
            file => rsdev_core::task::cargo_project(&root, file.as_deref()).unwrap_or(root),
        };
        if self.coverage_running {
            return self.report("La couverture est déjà en cours de mesure", cx);
        }
        self.coverage_running = true;
        self.report("Couverture : les tests tournent…", cx);
        let work = cx.background_spawn(async move { coverage::run(&root) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.coverage_running = false;
                match result {
                    Ok(measured) => {
                        let (covered, total) = coverage::totals(&measured);
                        this.status = format!(
                            "Couverture : {:.0} % ({covered} lignes sur {total}, {} fichier(s))",
                            coverage::percent(covered, total),
                            measured.len()
                        )
                        .into();
                        this.coverage = measured;
                    }
                    Err(error) => this.status = format!("Couverture : {error}").into(),
                }
                this.apply_coverage(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn clear_coverage(&mut self, cx: &mut Context<Self>) {
        self.coverage.clear();
        self.apply_coverage(cx);
        self.report("Couverture effacée", cx);
    }
}
