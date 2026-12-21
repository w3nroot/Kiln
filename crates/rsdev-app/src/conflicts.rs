//! La résolution des conflits : fusion, rebase, cherry-pick. Les fichiers en conflit à gauche ;
//! à droite, chaque bloc montre les deux côtés et se tranche d'un clic.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::merge::{self, Block, Choice, ConflictKind, Keep, Operation, Outcome, Segment};

pub enum ConflictEvent {
    /// Des fichiers ont changé sur le disque.
    Changed,
    /// L'opération est terminée (ou abandonnée) : on referme la vue.
    Finished(String),
    Failed(String),
    /// Ouvrir ce fichier dans l'éditeur (chemin relatif au dépôt).
    Open(String),
    Close,
}

pub struct ConflictView {
    root: PathBuf,
    op: Option<Operation>,
    /// (nôtre, leur), tels qu'on les montre.
    sides: (String, String),
    files: Vec<(String, ConflictKind)>,
    /// Les fichiers résolus depuis l'ouverture de la vue.
    resolved: Vec<String>,
    selected: usize,
    segments: Vec<Segment>,
    choices: Vec<Option<Choice>>,
    /// Les blocs réécrits à la main, qui l'emportent sur le choix.
    custom: Vec<Option<String>>,
    /// Le bloc en cours de réécriture, avec son champ de saisie.
    editing: Option<(usize, Entity<TextareaState>)>,
}

impl EventEmitter<ConflictEvent> for ConflictView {}

impl ConflictView {
    pub fn new(root: PathBuf) -> Self {
        let mut view = Self {
            root,
            op: None,
            sides: Default::default(),
            files: Vec::new(),
            resolved: Vec::new(),
            selected: 0,
            segments: Vec::new(),
            choices: Vec::new(),
            custom: Vec::new(),
            editing: None,
        };
        view.reload();
        view
    }

    /// Relit l'état de Git : l'opération, les fichiers restants, le fichier choisi.
    pub fn reload(&mut self) {
        self.op = merge::operation(&self.root);
        self.sides = merge::sides(&self.root);
        self.files = merge::conflicts(&self.root);
        self.selected = self.selected.min(self.files.len().saturating_sub(1));
        self.load_selected();
    }

    fn load_selected(&mut self) {
        self.segments.clear();
        self.choices.clear();
        self.custom.clear();
        self.editing = None;
        let Some((path, kind)) = self.files.get(self.selected) else {
            return;
        };
        if kind.has_blocks()
            && let Ok(text) = merge::read_conflict(&self.root, path)
        {
            self.segments = merge::parse(&text);
        }
        let blocks = self
            .segments
            .iter()
            .filter(|s| matches!(s, Segment::Conflict(_)))
            .count();
        self.choices = vec![None; blocks];
        self.custom = vec![None; blocks];
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.load_selected();
        cx.notify();
    }

    fn choose(&mut self, block: usize, choice: Option<Choice>, cx: &mut Context<Self>) {
        if let Some(slot) = self.choices.get_mut(block) {
            *slot = choice;
            self.custom[block] = None;
            self.editing = None;
            cx.notify();
        }
    }

    fn choose_all(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.choices.iter_mut().for_each(|c| *c = Some(choice));
        self.custom.iter_mut().for_each(|c| *c = None);
        self.editing = None;
        cx.notify();
    }

    /// Le résultat actuel d'un bloc : écrit à la main, ou issu du choix, ou le côté nôtre.
    fn block_text(&self, n: usize) -> String {
        if let Some(Some(text)) = self.custom.get(n) {
            return text.clone();
        }
        let block = self
            .segments
            .iter()
            .filter_map(|s| match s {
                Segment::Conflict(b) => Some(b),
                _ => None,
            })
            .nth(n);
        let choice = self
            .choices
            .get(n)
            .copied()
            .flatten()
            .unwrap_or(Choice::Ours);
        block.map_or(String::new(), |b| {
            merge::assemble(&[Segment::Conflict(b.clone())], &[Some(choice)])
        })
    }

    fn begin_edit(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.block_text(n);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 14)
                .default_value(text)
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.editing = Some((n, input));
        cx.notify();
    }

    fn apply_edit(&mut self, cx: &mut Context<Self>) {
        if let Some((n, input)) = self.editing.take() {
            let mut text = input.read(cx).value().to_string();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            if let Some(slot) = self.custom.get_mut(n) {
                *slot = Some(text);
            }
            // Un bloc réécrit compte comme tranché.
            if let Some(choice) = self.choices.get_mut(n) {
                choice.get_or_insert(Choice::Ours);
            }
            cx.notify();
        }
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        cx.emit(ConflictEvent::Failed(error));
    }

    /// Les blocs tranchés, enregistrés : le fichier est alors marqué comme résolu.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((path, _)) = self.files.get(self.selected).cloned() else {
            return;
        };
        let text = merge::assemble_custom(&self.segments, &self.choices, &self.custom);
        match merge::mark_resolved(&self.root, &path, &text) {
            Ok(()) => self.after_file(path, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    /// Le fichier n'a plus de marque de conflit (retouché dans l'éditeur) : on le marque résolu.
    fn accept_disk(&mut self, cx: &mut Context<Self>) {
        let Some((path, _)) = self.files.get(self.selected).cloned() else {
            return;
        };
        match merge::read_conflict(&self.root, &path)
            .and_then(|text| merge::mark_resolved(&self.root, &path, &text))
        {
            Ok(()) => self.after_file(path, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    fn take_whole(&mut self, side: Keep, cx: &mut Context<Self>) {
        let Some((path, _)) = self.files.get(self.selected).cloned() else {
            return;
        };
        match merge::take_side(&self.root, &path, side) {
            Ok(()) => self.after_file(path, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some((path, _)) = self.files.get(self.selected).cloned() else {
            return;
        };
        match merge::delete_file(&self.root, &path) {
            Ok(()) => self.after_file(path, cx),
            Err(error) => self.fail(error, cx),
        }
    }

    fn after_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.resolved.push(path);
        self.reload();
        cx.emit(ConflictEvent::Changed);
        cx.notify();
    }

    fn report(&mut self, result: Result<Outcome, String>, cx: &mut Context<Self>) {
        match result {
            Ok(Outcome::Done(summary)) => cx.emit(ConflictEvent::Finished(summary)),
            Ok(Outcome::Conflicts) => {
                // Le commit suivant du rebase a ses propres conflits.
                self.resolved.clear();
                self.selected = 0;
                self.reload();
                cx.emit(ConflictEvent::Changed);
                cx.notify();
            }
            Err(error) => self.fail(error, cx),
        }
    }

    fn proceed(&mut self, cx: &mut Context<Self>) {
        let result = merge::continue_operation(&self.root);
        self.report(result, cx);
    }

    fn skip(&mut self, cx: &mut Context<Self>) {
        let result = merge::skip_operation(&self.root);
        self.report(result, cx);
    }

    fn abort(&mut self, cx: &mut Context<Self>) {
        match merge::abort_operation(&self.root) {
            Ok(summary) => cx.emit(ConflictEvent::Finished(summary)),
            Err(error) => self.fail(error, cx),
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .op
            .as_ref()
            .map_or("Aucune opération en cours".to_owned(), Operation::title);
        let remaining = self.files.len();
        let ready = remaining == 0 && self.op.is_some();
        let is_rebase = matches!(
            self.op,
            Some(Operation::Rebase { .. } | Operation::CherryPick)
        );
        let continue_label = match self.op {
            Some(Operation::Merge { .. }) => "Valider la fusion",
            Some(Operation::Rebase { .. }) => "Continuer le rebase",
            _ => "Continuer",
        };
        h_flex()
            .flex_shrink_0()
            .h(px(48.))
            .px_3()
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().warning.opacity(0.10))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(match (remaining, &self.op) {
                                (0, Some(_)) => "Tous les conflits sont résolus.".to_owned(),
                                (n, _) => format!("{n} fichier(s) en conflit"),
                            }),
                    ),
            )
            .when(is_rebase, |d| {
                d.child(
                    Button::new("skip")
                        .label("Passer ce commit")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.skip(cx))),
                )
            })
            .child(
                Button::new("abort")
                    .label("Abandonner")
                    .small()
                    .danger()
                    .on_click(cx.listener(|this, _, _, cx| this.abort(cx))),
            )
            .child(
                Button::new("continue")
                    .label(continue_label)
                    .small()
                    .primary()
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| this.proceed(cx))),
            )
            .child(
                Button::new("close")
                    .label("Fermer")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ConflictEvent::Close))),
            )
    }

    fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.files.iter().enumerate().map(|(ix, (path, kind))| {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            v_flex()
                .id(("conflict-file", ix))
                .px_3()
                .py_1p5()
                .when(ix == self.selected, |d| d.bg(cx.theme().accent))
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().text_color(cx.theme().danger).child("●"))
                        .child(div().truncate().child(name.to_owned()))
                        .child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(dir.to_owned()),
                        ),
                )
                .child(
                    div()
                        .pl_5()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(kind.describe()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
        });
        let done = self.resolved.iter().map(|path| {
            h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .text_color(cx.theme().muted_foreground)
                .child(div().text_color(cx.theme().success).child("✓"))
                .child(div().truncate().child(path.clone()))
        });
        v_flex()
            .id("conflict-files")
            .w(px(280.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("À résoudre"),
            )
            .children(rows)
            .when(!self.resolved.is_empty(), |d| {
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Résolus"),
                )
                .children(done)
            })
    }

    /// Du texte sans conflit : quelques lignes de contexte aux bords, le reste replié.
    fn render_context(&self, text: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let lines: Vec<&str> = text.lines().collect();
        let (head, hidden, tail) = if lines.len() > 6 {
            (&lines[..3], lines.len() - 6, &lines[lines.len() - 3..])
        } else {
            (&lines[..], 0, &lines[..0])
        };
        let code = |lines: &[&str]| {
            v_flex().children(
                lines
                    .iter()
                    .map(|l| div().child(if l.is_empty() { " " } else { l }.to_owned())),
            )
        };
        v_flex()
            .px_3()
            .py_1()
            .font_family("Menlo")
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(code(head))
            .when(hidden > 0, |d| {
                d.child(
                    div()
                        .py_0p5()
                        .italic()
                        .child(format!("⋯ {hidden} lignes sans conflit ⋯")),
                )
                .child(code(tail))
            })
    }

    fn render_side(
        &self,
        title: &str,
        text: &str,
        color: Hsla,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w_0()
            .border_1()
            .border_color(if chosen { color } else { cx.theme().border })
            .rounded_md()
            .overflow_hidden()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(color.opacity(0.25))
                    .truncate()
                    .child(title.to_owned()),
            )
            .child(
                v_flex()
                    .px_2()
                    .py_1()
                    .bg(color.opacity(0.08))
                    .font_family("Menlo")
                    .text_xs()
                    .children(if text.is_empty() {
                        vec![
                            div()
                                .italic()
                                .text_color(cx.theme().muted_foreground)
                                .child("(rien)".to_owned()),
                        ]
                    } else {
                        text.lines()
                            .map(|l| div().child(if l.is_empty() { " " } else { l }.to_owned()))
                            .collect()
                    }),
            )
    }

    fn render_block(
        &self,
        n: usize,
        total: usize,
        block: &Block,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let choice = self.choices.get(n).copied().flatten();
        let ours_color = cx.theme().info;
        let theirs_color = cx.theme().success;
        // Un segment du contrôle : l'état choisi est plein, et « nôtre » / « leur » portent la couleur de leur colonne.
        let button = |id: &'static str,
                      label: &'static str,
                      mine: Choice,
                      dot: Option<Hsla>,
                      cx: &mut Context<Self>| {
            let selected = choice == Some(mine);
            h_flex()
                .id((id, n))
                .gap_1p5()
                .items_center()
                .px_2p5()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .text_xs()
                .when(selected, |d| {
                    d.bg(cx.theme().primary)
                        .text_color(cx.theme().primary_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |d| {
                    d.text_color(cx.theme().muted_foreground).hover(|d| {
                        d.bg(cx.theme().list_hover)
                            .text_color(cx.theme().foreground)
                    })
                })
                .children(dot.map(|color| div().size(px(8.)).rounded_full().bg(color)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(n, Some(mine), cx)))
        };
        let result = choice.map(|_| self.block_text(n));
        let editing = self
            .editing
            .as_ref()
            .filter(|(m, _)| *m == n)
            .map(|(_, i)| i.clone());
        v_flex()
            .mx_3()
            .my_2()
            .p_2()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(if choice.is_some() {
                cx.theme().success
            } else {
                cx.theme().warning
            })
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Conflit {} sur {total}", n + 1)),
                    )
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .p_0p5()
                            .gap_0p5()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().sidebar)
                            .child(button(
                                "ours",
                                "Garder le nôtre",
                                Choice::Ours,
                                Some(ours_color),
                                cx,
                            ))
                            .child(button(
                                "theirs",
                                "Garder le leur",
                                Choice::Theirs,
                                Some(theirs_color),
                                cx,
                            ))
                            .child(button("both", "Les deux", Choice::OursThenTheirs, None, cx))
                            .child(button(
                                "both-r",
                                "Les deux, inversés",
                                Choice::TheirsThenOurs,
                                None,
                                cx,
                            )),
                    )
                    .child(
                        Button::new(("edit", n))
                            .label("Modifier…")
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.begin_edit(n, window, cx)
                            })),
                    )
                    .when(choice.is_some(), |d| {
                        d.child(
                            Button::new(("undo", n))
                                .label("Défaire")
                                .xsmall()
                                .ghost()
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.choose(n, None, cx)),
                                ),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(self.render_side(
                        &self.sides.0,
                        &block.ours,
                        ours_color,
                        matches!(
                            choice,
                            Some(Choice::Ours | Choice::OursThenTheirs | Choice::TheirsThenOurs)
                        ),
                        cx,
                    ))
                    .child(self.render_side(
                        &self.sides.1,
                        &block.theirs,
                        theirs_color,
                        matches!(
                            choice,
                            Some(Choice::Theirs | Choice::OursThenTheirs | Choice::TheirsThenOurs)
                        ),
                        cx,
                    )),
            )
            .when_some(block.base.clone(), |d, base| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "Version d'origine : {}",
                            base.lines().next().unwrap_or("(vide)")
                        )),
                )
            })
            .when_some(editing, |d, input| {
                d.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Résultat (à écrire)"),
                        )
                        .child(Textarea::new(&input))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new(("apply-edit", n))
                                        .label("Appliquer")
                                        .xsmall()
                                        .primary()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.apply_edit(cx)),
                                        ),
                                )
                                .child(
                                    Button::new(("cancel-edit", n))
                                        .label("Annuler")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.editing = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when(
                self.editing.as_ref().is_none_or(|(m, _)| *m != n),
                |d| match result {
                    Some(text) => d.child(self.render_side(
                        "Résultat",
                        &text,
                        cx.theme().foreground,
                        false,
                        cx,
                    )),
                    None => d,
                },
            )
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((path, kind)) = self.files.get(self.selected).cloned() else {
            let text = if self.op.is_some() {
                "Tous les conflits sont résolus : continuez pour terminer."
            } else {
                "Rien à résoudre."
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element();
        };
        let open_path = path.clone();
        let total = self.choices.len();
        let decided = self.choices.iter().flatten().count();
        let toolbar = h_flex()
            .flex_shrink_0()
            .h(px(40.))
            .px_3()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(path),
            )
            .child(div().flex_1())
            .child(
                Button::new("open-editor")
                    .label("Ouvrir dans l'éditeur")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ConflictEvent::Open(open_path.clone()))
                    })),
            )
            .when(kind.has_blocks() && total > 0, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{decided} / {total} tranchés")),
                )
                .child(
                    Button::new("all-ours")
                        .label("Tout le nôtre")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.choose_all(Choice::Ours, cx))),
                )
                .child(
                    Button::new("all-theirs")
                        .label("Tout le leur")
                        .xsmall()
                        .ghost()
                        .on_click(
                            cx.listener(|this, _, _, cx| this.choose_all(Choice::Theirs, cx)),
                        ),
                )
                .child(
                    Button::new("save")
                        .label("Marquer comme résolu")
                        .xsmall()
                        .primary()
                        .disabled(decided < total)
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
            });
        let body: AnyElement = if kind.has_blocks() && total == 0 {
            v_flex()
                    .p_4()
                    .gap_3()
                    .child(div().child("Plus aucune marque de conflit dans ce fichier : il a été retouché dans l'éditeur."))
                    .child(
                        Button::new("accept-disk")
                            .label("Marquer comme résolu")
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.accept_disk(cx))),
                    )
                    .into_any_element()
        } else if kind.has_blocks() {
            let mut n = 0;
            let items: Vec<AnyElement> = self
                .segments
                .iter()
                .map(|segment| match segment {
                    Segment::Text(text) => self.render_context(text, cx).into_any_element(),
                    Segment::Conflict(block) => {
                        let element = self.render_block(n, total, block, cx).into_any_element();
                        n += 1;
                        element
                    }
                })
                .collect();
            v_flex()
                .id("conflict-blocks")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(items)
                .into_any_element()
        } else {
            let keep = merge::surviving_side(kind);
            v_flex()
                .p_4()
                .gap_3()
                .child(div().child(format!("Ce fichier est {}.", kind.describe())))
                .child(
                    h_flex()
                        .gap_2()
                        .when_some(keep, |d, side| {
                            d.child(
                                Button::new("keep-file")
                                    .label("Garder le fichier")
                                    .primary()
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.take_whole(side, cx)
                                        }),
                                    ),
                            )
                        })
                        .child(
                            Button::new("delete-file")
                                .label("Supprimer le fichier")
                                .danger()
                                .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                        ),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .min_w_0()
            .child(toolbar)
            .child(body)
            .into_any_element()
    }
}

impl Render for ConflictView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().size_full().child(self.render_header(cx)).child(
            h_flex()
                .flex_1()
                .min_h_0()
                .child(self.render_files(cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(self.render_detail(cx)),
                ),
        )
    }
}
