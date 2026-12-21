//! La qualité du code : l'outil que le projet configure (Prettier, Biome, ESLint, Ruff…) formate, corrige et analyse
//! le fichier, à l'enregistrement ou à la demande. Sans outil configuré, le serveur de langage reste le formateur.

use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range};
use rsdev_core::quality::{self, Issue, Saved, Tool};

use super::*;

/// Ce que fait une demande d'outils sur un fichier.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Apply {
    /// Remplace le texte et enregistre, si rien n'a bougé entre-temps.
    Save,
    /// Remplace le texte seulement : l'enregistrement reste au choix de la personne.
    Edit,
}

fn text_hash(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn names(steps: &[Tool]) -> String {
    steps
        .iter()
        .map(|t| t.name())
        .collect::<Vec<_>>()
        .join(" + ")
}

fn diagnostic(issue: &Issue, source: &str) -> Diagnostic {
    let start = Position::new(issue.line.saturating_sub(1), issue.column.saturating_sub(1));
    let end = Position::new(
        issue.end_line.saturating_sub(1),
        issue.end_column.saturating_sub(1).max(start.character + 1),
    );
    Diagnostic {
        range: Range::new(start, end),
        severity: Some(if issue.error {
            DiagnosticSeverity::ERROR
        } else {
            DiagnosticSeverity::WARNING
        }),
        code: issue.rule.clone().map(NumberOrString::String),
        source: Some(source.to_owned()),
        message: issue.message.clone(),
        ..Diagnostic::default()
    }
}

impl Workspace {
    /// Les outils du projet pour ce fichier : formateur et correcteur qu'il faudrait lancer maintenant.
    fn quality_chain(&self, path: &Path, format: bool, fix: bool) -> bool {
        let Some(root) = &self.root else {
            return false;
        };
        (format && quality::formatter_for(root, path).is_some())
            || (fix && quality::linter_for(root, path).is_some())
    }

    /// Dit une seule fois par outil et par session qu'il est configuré sans être installé.
    fn quality_failure(&mut self, error: String, cx: &mut Context<Self>) {
        if error.contains("introuvable") && !self.quality_warned.insert(error.clone()) {
            return;
        }
        self.report(error, cx);
    }

    /// Lance les outils du projet sur le texte du fichier, hors du fil de l'interface, puis applique le résultat.
    fn run_quality(
        &mut self,
        path: PathBuf,
        format: bool,
        fix: bool,
        apply: Apply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(root), Some(ix)) = (
            self.root.clone(),
            self.tabs.iter().position(|t| t.document.path() == path),
        ) else {
            return;
        };
        let original = self.tabs[ix].editor.read(cx).value().to_string();
        let sent = original.clone();
        let file = path.clone();
        let work =
            cx.background_spawn(async move { quality::on_save(&root, &file, &sent, format, fix) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(Some(saved)) => this.apply_quality(path, original, saved, apply, window, cx),
                Ok(None) => this.report("Aucun outil de qualité configuré pour ce fichier", cx),
                Err(error) => this.quality_failure(error, cx),
            })
            .ok();
        })
        .detach();
    }

    fn apply_quality(
        &mut self,
        path: PathBuf,
        original: String,
        saved: Saved,
        apply: Apply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.document.path() == path) else {
            return;
        };
        let editor = self.tabs[ix].editor.clone();
        // La saisie a repris pendant que l'outil travaillait : le résultat ne correspond plus à ce qu'on voit.
        if editor.read(cx).value() != original || (apply == Apply::Save && self.tabs[ix].modified) {
            return;
        }
        let label = names(&saved.steps);
        if saved.text == original {
            if apply == Apply::Edit {
                self.report(format!("{label} : rien à changer"), cx);
            }
            return;
        }
        editor.update(cx, |editor, cx| {
            let cursor = editor.cursor_position();
            editor.set_selected_range(0..editor.text().len(), cx);
            editor.replace(saved.text.clone(), window, cx);
            editor.set_cursor_position(cursor, window, cx);
        });
        if apply == Apply::Edit {
            self.on_edit(&editor, cx);
            return self.report(
                format!("{label} : fichier modifié — ⌘S pour l'enregistrer"),
                cx,
            );
        }
        match self.tabs[ix].document.save(&saved.text, false) {
            Ok(()) => {
                self.tabs[ix].modified = false;
                self.keep_version(&path, &saved.text, cx);
                self.sync_changed(&path, &saved.text);
                self.sync_saved(&path);
                self.refresh_git(cx);
                self.load_blame(path.clone(), cx);
                self.report(format!("{} enregistré ({label})", path.display()), cx);
                self.lint_file(path, cx);
            }
            Err(error) => self.report(format!("Échec de l'enregistrement : {error}"), cx),
        }
    }

    /// À l'enregistrement : corrections puis formatage par les outils du projet, selon les réglages.
    pub(super) fn quality_on_save(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (format, fix) = (self.state.format_on_save, self.state.fix_on_save);
        if self.quality_chain(path, format, fix) {
            self.run_quality(path.to_path_buf(), format, fix, Apply::Save, window, cx);
        }
    }

    /// Le projet configure un formateur pour ce fichier : le serveur de langage n'a pas à le reformater.
    pub(super) fn external_formatter(&self, path: &Path) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| quality::formatter_for(root, path).is_some())
    }

    /// « Reformater » à la demande : l'outil du projet s'il y en a un.
    pub(super) fn quality_format(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.active_path() else {
            return false;
        };
        if !self.quality_chain(&path, true, false) {
            return false;
        }
        self.run_quality(path, true, false, Apply::Edit, window, cx);
        true
    }

    /// « Corriger » : les corrections automatiques du linter, puis le formatage, sans enregistrer.
    pub(super) fn quality_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_path() else {
            return;
        };
        if !self.quality_chain(&path, true, true) {
            return self.report("Aucun outil de qualité configuré pour ce fichier", cx);
        }
        self.run_quality(path, true, true, Apply::Edit, window, cx);
    }

    /// Analyse le fichier avec le linter du projet et souligne ses problèmes dans l'éditeur.
    ///
    /// Trois garde-fous pour que ce soit invisible : un texte déjà analysé n'est pas relancé, un seul processus tourne par
    /// fichier (si le texte change pendant ce temps, une nouvelle analyse suit), et tout se passe hors du fil de l'interface.
    pub(super) fn lint_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.sync_settings();
        let (Some(root), true) = (self.root.clone(), self.state.lint) else {
            return;
        };
        if rsdev_core::structured::is_structured(&path) {
            return self.check_structured(path, root, cx);
        }
        let Some(tool) = quality::linter_for(&root, &path) else {
            self.lint.remove(&path);
            self.lint_hash.remove(&path);
            return;
        };
        let Some(ix) = self.tabs.iter().position(|t| t.document.path() == path) else {
            return;
        };
        let text = self.tabs[ix].editor.read(cx).value().to_string();
        let hash = text_hash(&text);
        if self.lint_hash.get(&path) == Some(&hash) && self.lint.contains_key(&path) {
            return;
        }
        if !self.lint_running.insert(path.clone()) {
            self.lint_dirty.insert(path);
            return;
        }
        let file = path.clone();
        let work = cx.background_spawn(async move { quality::lint(tool, &root, &file, &text) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.lint_running.remove(&path);
                match result {
                    Ok(issues) => {
                        let marks = issues.iter().map(|i| diagnostic(i, tool.name())).collect();
                        this.lint.insert(path.clone(), marks);
                        this.lint_hash.insert(path.clone(), hash);
                    }
                    Err(error) => {
                        this.lint.remove(&path);
                        this.lint_hash.remove(&path);
                        this.quality_failure(format!("{} : {error}", tool.name()), cx);
                    }
                }
                if let Some(ix) = this.tabs.iter().position(|t| t.document.path() == path) {
                    this.apply_diagnostics(ix, cx);
                }
                if this.lint_dirty.remove(&path) {
                    this.lint_file(path, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Les fichiers JSON, YAML et TOML : erreurs de syntaxe, et écarts au schéma s'il y en a un. Même garde-fous que le
    /// linter : un texte déjà vu n'est pas relu, une seule vérification par fichier à la fois, hors du fil de l'interface
    /// (un schéma lu sur le réseau peut tarder).
    fn check_structured(&mut self, path: PathBuf, root: PathBuf, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t.document.path() == path) else {
            return;
        };
        let text = self.tabs[ix].editor.read(cx).value().to_string();
        let hash = text_hash(&text);
        if self.lint_hash.get(&path) == Some(&hash) && self.lint.contains_key(&path) {
            return;
        }
        if !self.lint_running.insert(path.clone()) {
            self.lint_dirty.insert(path);
            return;
        }
        let file = path.clone();
        let work =
            cx.background_spawn(async move { rsdev_core::structured::check(&root, &file, &text) });
        cx.spawn(async move |this, cx| {
            let issues = work.await;
            this.update(cx, |this, cx| {
                this.lint_running.remove(&path);
                let marks = issues
                    .iter()
                    .map(|i| {
                        let source = match i.rule.as_deref() {
                            Some("schema") => "Schéma".to_owned(),
                            Some(kind) => kind.to_uppercase(),
                            None => "Fichier".to_owned(),
                        };
                        diagnostic(i, &source)
                    })
                    .collect();
                this.lint.insert(path.clone(), marks);
                this.lint_hash.insert(path.clone(), hash);
                if let Some(ix) = this.tabs.iter().position(|t| t.document.path() == path) {
                    this.apply_diagnostics(ix, cx);
                }
                if this.lint_dirty.remove(&path) {
                    this.lint_file(path, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Relance l'analyse après une pause de frappe : chaque nouvelle frappe repousse l'échéance.
    pub(super) fn schedule_lint(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(root) = &self.root else {
            return;
        };
        if !self.state.lint
            || !self.state.lint_on_type
            || (quality::linter_for(root, &path).is_none()
                && !rsdev_core::structured::is_structured(&path))
        {
            return;
        }
        let pause = std::time::Duration::from_millis(u64::from(self.state.lint_pause_ms));
        self.lint_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            this.update(cx, |this, cx| this.lint_file(path, cx)).ok();
        }));
    }

    /// Les problèmes du linter pour un fichier, à fusionner avec ceux du serveur de langage.
    pub(super) fn lint_marks(&self, path: &Path) -> Vec<Diagnostic> {
        self.lint.get(path).cloned().unwrap_or_default()
    }

    /// Une commande du panneau Sécurité, lancée depuis la palette : le panneau s'ouvre sur son résultat.
    pub(super) fn security_command(
        &mut self,
        command: crate::security_view::SecurityCommand,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            command,
            SecurityCommand::Vulnerabilities | SecurityCommand::Updates | SecurityCommand::History
        ) {
            self.panel = Some(Panel::Security);
        }
        self.security
            .update(cx, |security, cx| security.command(command, cx));
        cx.notify();
    }

    /// Analyse le fichier actif avec le linter du projet, même si l'analyse automatique est désactivée.
    pub(super) fn quality_lint(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_path() else {
            return;
        };
        let Some(root) = self.root.clone() else {
            return;
        };
        if quality::linter_for(&root, &path).is_none() {
            return self.report("Aucun linter configuré pour ce fichier (ESLint, Ruff)", cx);
        }
        let was = std::mem::replace(&mut self.state.lint, true);
        self.lint_file(path, cx);
        self.state.lint = was;
        self.report("Analyse du linter lancée", cx);
    }

    /// Lance une commande de qualité de tout le projet (« formater le projet », « corriger le projet »…).
    pub(super) fn quality_project(&mut self, what: &str, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let tasks = quality::project_tasks(&root);
        match tasks.into_iter().find(|t| t.label.contains(what)) {
            Some(task) => self.run_task(task, cx),
            None => {
                let missing = quality::detect(&root)
                    .into_iter()
                    .find(|d| !d.installed)
                    .map(|d| format!(" — {}", d.tool.install_hint()))
                    .unwrap_or_default();
                self.report(
                    format!("Aucun outil de qualité installé pour « {what} »{missing}"),
                    cx,
                )
            }
        }
    }
}
