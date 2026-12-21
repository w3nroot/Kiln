//! Fusion, rebase et conflits : aperçu avant d'agir, opération qui reste ouverte sur les
//! conflits, écran de résolution et bandeau « opération en cours ».

use rsdev_core::merge::{self, MergeMode, Operation, Outcome, Preview};

use super::{gitmore::GitChoice, *};
use crate::conflicts::{ConflictEvent, ConflictView};

fn summary(preview: &Preview, rebase: bool) -> String {
    let flow = if rebase {
        format!(
            "{} commit(s) à rejouer sur {} déjà là",
            preview.outgoing, preview.incoming
        )
    } else {
        format!("{} commit(s) à intégrer", preview.incoming)
    };
    let conflicts = match preview.conflicts.as_slice() {
        [] => "aucun conflit prévu".to_owned(),
        files => {
            let shown: Vec<_> = files.iter().take(3).map(String::as_str).collect();
            let more = files.len().saturating_sub(3);
            format!(
                "{} conflit(s) prévu(s) : {}{}",
                files.len(),
                shown.join(", "),
                if more > 0 {
                    format!(" et {more} autre(s)")
                } else {
                    String::new()
                }
            )
        }
    };
    format!("{flow} — {conflicts}")
}

impl Workspace {
    /// Montre ce que donnerait la fusion, puis demande comment la faire.
    pub(super) fn merge_branch(
        &mut self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let preview = match merge::preview(&root, branch) {
            Ok(preview) => preview,
            Err(error) => return self.report(format!("Git : {error}"), cx),
        };
        if preview.up_to_date {
            return self.report(format!("Déjà à jour avec {branch}"), cx);
        }
        let detail = summary(&preview, false);
        let mut items = vec![
            (
                "auto".to_owned(),
                format!("Fusionner {branch}"),
                if preview.fast_forward {
                    format!("avance rapide, sans commit de fusion — {detail}")
                } else {
                    detail.clone()
                },
            ),
            (
                "commit".to_owned(),
                "Toujours créer un commit de fusion".to_owned(),
                detail,
            ),
            (
                "squash".to_owned(),
                "Fusion en un seul commit (squash)".to_owned(),
                "les changements arrivent dans l'index, vous écrivez le commit".to_owned(),
            ),
        ];
        if !preview.fast_forward {
            items.push((
                "ff".to_owned(),
                "Avance rapide uniquement".to_owned(),
                "refusé : les branches ont divergé".to_owned(),
            ));
        }
        self.merge_target = Some(branch.to_owned());
        self.choose_from(
            GitChoice::MergeHow,
            "Comment fusionner ?",
            items,
            "Rien à fusionner",
            window,
            cx,
        );
    }

    pub(super) fn rebase_onto(
        &mut self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repository(cx) else {
            return;
        };
        let preview = match merge::preview(&root, branch) {
            Ok(preview) => preview,
            Err(error) => return self.report(format!("Git : {error}"), cx),
        };
        if preview.up_to_date {
            return self.report(format!("Déjà à jour avec {branch}"), cx);
        }
        let items = vec![(
            "go".to_owned(),
            format!("Rejouer la branche sur {branch}"),
            summary(&preview, true),
        )];
        self.merge_target = Some(branch.to_owned());
        self.choose_from(
            GitChoice::RebaseHow,
            "Rebase",
            items,
            "Rien à rejouer",
            window,
            cx,
        );
    }

    pub(super) fn run_merge(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(branch), Some(root)) = (self.merge_target.take(), self.repository(cx)) else {
            return;
        };
        let mode = match key {
            "commit" => MergeMode::Commit,
            "squash" => MergeMode::Squash,
            "ff" => MergeMode::FastForwardOnly,
            _ => MergeMode::Auto,
        };
        let result = merge::merge_with(&root, &branch, mode);
        self.finish_operation(result, window, cx);
    }

    pub(super) fn run_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(branch), Some(root)) = (self.merge_target.take(), self.repository(cx)) else {
            return;
        };
        let result = merge::start_rebase(&root, &branch);
        self.finish_operation(result, window, cx);
    }

    fn finish_operation(
        &mut self,
        result: Result<Outcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(Outcome::Done(summary)) => {
                self.conflicts = None;
                self.after_git(Ok(summary), window, cx);
            }
            Ok(Outcome::Conflicts) => {
                self.after_git(Ok("Conflits à résoudre".to_owned()), window, cx);
                self.show_conflicts(window, cx);
            }
            Err(error) => self.after_git(Err(error), window, cx),
        }
    }

    /// Ouvre l'écran de résolution des conflits de l'opération en cours.
    pub(super) fn show_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.save_all(cx) {
            let view = cx.new(|_| ConflictView::new(root));
            let subscription =
                cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                    ConflictEvent::Changed => this.refresh_from_disk(window, cx),
                    ConflictEvent::Finished(summary) => {
                        this.conflicts = None;
                        this.refresh_from_disk(window, cx);
                        this.report(summary.clone(), cx);
                        this.focus_editor(window, cx);
                    }
                    ConflictEvent::Failed(error) => {
                        let line = error.lines().next().unwrap_or_default();
                        this.report(format!("Git : {line}"), cx);
                    }
                    ConflictEvent::Open(path) => {
                        this.conflicts = None;
                        if let Some(root) = this.root.clone() {
                            this.open_file(root.join(path), window, cx);
                        }
                    }
                    ConflictEvent::Close => {
                        this.conflicts = None;
                        this.focus_editor(window, cx);
                    }
                });
            self.commit = None;
            self.conflicts = Some((view, subscription));
            cx.notify();
        }
    }

    pub(super) fn open_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_none() {
            return self.report("Aucune fusion ni rebase en cours", cx);
        }
        self.show_conflicts(window, cx);
    }

    /// Termine l'opération en cours (valide la fusion, passe au commit suivant du rebase).
    pub(super) fn continue_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let result = merge::continue_operation(&root);
        self.finish_operation(result, window, cx);
    }

    pub(super) fn abort_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        self.conflicts = None;
        let result = merge::abort_operation(&root);
        self.after_git(result, window, cx);
    }

    /// Le bandeau « fusion / rebase en cours », visible partout dans la fenêtre.
    pub(super) fn render_operation_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let op = self.operation.as_ref()?;
        if self.conflicts.is_some() {
            return None;
        }
        let rebase = matches!(op, Operation::Rebase { .. });
        Some(
            h_flex()
                .flex_shrink_0()
                .h(px(34.))
                .px_3()
                .gap_2()
                .items_center()
                .bg(cx.theme().warning.opacity(0.18))
                .border_b_1()
                .border_color(cx.theme().warning.opacity(0.4))
                .text_sm()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(op.title()))
                .child(div().flex_1())
                .child(
                    Button::new("op-resolve")
                        .label(if rebase {
                            "Résoudre et continuer"
                        } else {
                            "Résoudre les conflits"
                        })
                        .xsmall()
                        .primary()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_conflicts(window, cx)),
                        ),
                )
                .child(
                    Button::new("op-abort")
                        .label("Abandonner")
                        .xsmall()
                        .ghost()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.abort_operation(window, cx)),
                        ),
                ),
        )
    }
}
