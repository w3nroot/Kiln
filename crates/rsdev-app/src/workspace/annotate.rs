//! L'annotation d'un fichier (blame), à la manière d'IntelliJ : une colonne à gauche des numéros de ligne donne la date
//! et l'auteur de chaque ligne, une infobulle au survol donne le commit, et un clic ouvre l'historique sur lui.

use super::gitmore::GitChoice;
use super::*;

/// Ce que dit la couleur de la colonne d'annotation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// Plus la ligne est récente, plus la teinte est marquée.
    Age,
    /// Une couleur par auteur.
    Author,
}

/// La largeur de la colonne et celle de l'infobulle.
const COLUMN_WIDTH: f32 = 190.;
const POPUP_WIDTH: f32 = 420.;
/// L'infobulle commence après la date : on peut descendre le long des dates sans passer par elle.
const POPUP_LEFT: f32 = 72.;
/// La place qu'il lui faut pour s'ouvrir sous la ligne ; sinon elle va du côté le plus grand.
const POPUP_ROOM: f32 = 270.;
/// Le temps que la souris doit passer sur une ligne avant que l'infobulle s'ouvre, puis qu'elle change de ligne : on peut
/// ainsi rejoindre son bouton en frôlant une autre ligne.
const OPEN_DELAY: u64 = 300;
const SWITCH_DELAY: u64 = 220;

/// Le blâme du texte tel qu'il est maintenant (suivi des modifications non enregistrées), ligne par ligne.
#[derive(Default)]
pub(super) struct LiveBlame(std::cell::RefCell<Vec<git::BlameLine>>);

impl LiveBlame {
    pub(super) fn set(&self, lines: Vec<git::BlameLine>) {
        *self.0.borrow_mut() = lines;
    }

    pub(super) fn line(&self, row: usize) -> Option<git::BlameLine> {
        self.0.borrow().get(row).cloned()
    }

    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

/// Une ligne visible de la colonne : son numéro, sa place à l'écran et ce que l'on sait d'elle.
#[derive(Clone)]
struct Row {
    row: usize,
    bounds: Bounds<Pixels>,
    blame: git::BlameLine,
}

/// L'infobulle ouverte sur une ligne de la colonne.
pub(super) struct BlameHover {
    path: PathBuf,
    row: usize,
    blame: git::BlameLine,
    /// Le message entier du commit, lu à l'ouverture.
    message: Option<String>,
    /// La place de la colonne et celle de la ligne, en coordonnées de la fenêtre.
    column: Bounds<Pixels>,
    line: Bounds<Pixels>,
    /// La place de l'infobulle, connue une fois dessinée.
    shown: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    _load: Task<()>,
}

impl BlameHover {
    /// Le message du commit, sans son titre.
    fn body(&self) -> &str {
        self.message
            .as_deref()
            .and_then(|m| m.split_once('\n'))
            .map_or("", |(_, rest)| rest.trim())
    }

    fn covers(&self, position: Point<Pixels>) -> bool {
        self.shown
            .get()
            .is_some_and(|bounds| bounds.contains(&position))
    }

    /// Sous la ligne (`true`) ou au-dessus, et la hauteur disponible de ce côté. La ligne reste toujours visible.
    fn side(&self) -> (bool, Pixels) {
        let below = self.column.bottom() - self.line.bottom();
        let above = self.line.top() - self.column.top();
        if below >= px(POPUP_ROOM) || below >= above {
            (true, below)
        } else {
            (false, above)
        }
    }
}

/// Les initiales d'un auteur, pour sa pastille.
fn initials(author: &str) -> String {
    author
        .split_whitespace()
        .take(2)
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .collect()
}

/// L'intensité d'une ligne d'après son âge : 4 sous une semaine, jusqu'à 1 sous un an, rien au-delà.
fn heat(age_seconds: i64) -> Option<u8> {
    const DAY: i64 = 86_400;
    match age_seconds {
        ..0 => Some(4),
        a if a < 7 * DAY => Some(4),
        a if a < 30 * DAY => Some(3),
        a if a < 180 * DAY => Some(2),
        a if a < 365 * DAY => Some(1),
        _ => None,
    }
}

/// « 15/12/26  Ada Lovelace » ; vide pour une ligne pas encore validée.
fn label(blame: &git::BlameLine) -> String {
    if !blame.committed() {
        return String::new();
    }
    let mut author: String = blame.author.chars().take(17).collect();
    if blame.author.chars().count() > 17 {
        author.push('…');
    }
    format!("{}  {author}", blame.date_short())
}

fn now() -> i64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |since| since.as_secs() as i64)
}

impl Workspace {
    /// Remet à jour le blâme de chaque onglet : suivi de ce qui a été tapé depuis l'enregistrement.
    pub(super) fn apply_annotation(&mut self, cx: &mut Context<Self>) {
        let now = now();
        for tab in &self.tabs {
            let Some(details) = self.blame_details.get(tab.document.path()) else {
                tab.annotation.clear();
                continue;
            };
            let lines = if tab.modified {
                let text = tab.editor.read(cx).value();
                git::remap_blame(tab.document.saved_text(), &text, details, now)
            } else {
                details.clone()
            };
            tab.annotation.set(lines);
        }
        self.blame_hover = None;
        self.blame_pending = None;
        cx.notify();
    }

    pub(super) fn toggle_annotation(&mut self, cx: &mut Context<Self>) {
        self.annotate = !self.annotate;
        self.apply_annotation(cx);
        self.report(
            if self.annotate {
                "Annotation : survolez une ligne de la colonne pour son commit, cliquez pour l'historique"
            } else {
                "Annotation retirée"
            },
            cx,
        );
    }

    /// Passe de la couleur d'ancienneté à la couleur par auteur, et inversement (et active l'annotation).
    pub(super) fn toggle_annotate_mode(&mut self, cx: &mut Context<Self>) {
        self.annotate_mode = match self.annotate_mode {
            Mode::Age => Mode::Author,
            Mode::Author => Mode::Age,
        };
        self.annotate = true;
        self.apply_annotation(cx);
        self.report(
            match self.annotate_mode {
                Mode::Age => "Annotation : couleur selon l'ancienneté",
                Mode::Author => "Annotation : une couleur par auteur",
            },
            cx,
        );
    }

    /// La colonne d'annotation, à gauche des numéros de ligne. Elle se place après l'éditeur dans la mise en page, pour lire
    /// la disposition que celui-ci vient de calculer (défilement compris).
    pub(super) fn render_annotation_column(
        &self,
        editor: Entity<EditorState>,
        blame: std::rc::Rc<LiveBlame>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let workspace = cx.entity().downgrade();
        let mode = self.annotate_mode;
        let now = now();
        let scrolled = editor.clone();
        let marked = self.blame_hover.as_ref().map(|hover| hover.row);
        canvas(
            move |_, _, cx| {
                let state = editor.read(cx);
                let Some(visible) = state.visible_row_range() else {
                    return Vec::new();
                };
                visible
                    .filter_map(|row| {
                        Some(Row {
                            row,
                            bounds: state.row_bounds(row)?,
                            blame: blame.line(row)?,
                        })
                    })
                    .collect::<Vec<_>>()
            },
            move |column, rows, window, cx| {
                let theme = cx.theme();
                let (accent, border, muted) = (theme.primary, theme.border, theme.muted_foreground);
                let strong = theme.foreground;
                let font_size = theme.mono_font_size * 0.85;
                let font = gpui::font(theme.mono_font_family.clone());
                window.with_content_mask(Some(ContentMask { bounds: column }), |window| {
                    for row in &rows {
                        let area = Bounds::new(
                            point(column.left(), row.bounds.top()),
                            size(column.size.width, row.bounds.size.height),
                        );
                        if row.blame.committed() {
                            let color = match mode {
                                Mode::Age => heat(now - row.blame.time)
                                    .map(|level| accent.opacity(0.06 + 0.06 * f32::from(level))),
                                Mode::Author => Some(gpui::hsla(
                                    git::author_hue(&row.blame.author) / 360.0,
                                    0.6,
                                    0.55,
                                    0.22,
                                )),
                            };
                            if let Some(color) = color {
                                window.paint_quad(fill(area, color));
                            }
                        }
                        let hovered = marked == Some(row.row);
                        if hovered {
                            window.paint_quad(fill(area, strong.opacity(0.08)));
                            window.paint_quad(fill(
                                Bounds::new(area.origin, size(px(3.), area.size.height)),
                                accent,
                            ));
                        }
                        let text: SharedString = label(&row.blame).into();
                        if text.is_empty() {
                            continue;
                        }
                        let run = TextRun {
                            len: text.len(),
                            font: font.clone(),
                            color: if hovered { strong } else { muted },
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = window
                            .text_system()
                            .shape_line(text, font_size, &[run], None);
                        // La hauteur d'une rangée, même quand la ligne se replie sur plusieurs.
                        let height = row.bounds.size.height.min(px(24.));
                        let origin = point(column.left() + px(8.), row.bounds.top());
                        line.paint(origin, height, TextAlign::Left, None, window, cx)
                            .ok();
                    }
                });
                // Un filet entre la colonne et les numéros de ligne.
                window.paint_quad(fill(
                    Bounds::new(
                        point(column.right() - px(1.), column.top()),
                        size(px(1.), column.size.height),
                    ),
                    border,
                ));
                // La molette sur la colonne fait défiler le code, comme sur les numéros de ligne.
                let (wheel, closing) = (scrolled.clone(), workspace.clone());
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !column.contains(&event.position) {
                        return;
                    }
                    let delta = event.delta.pixel_delta(window.line_height()).y;
                    wheel.update(cx, |state, cx| {
                        state.scroll_by_y_f64(f64::from(f32::from(delta)), cx);
                    });
                    closing
                        .update(cx, |this, cx| this.close_blame_hover(cx))
                        .ok();
                });
                let (moving, hovered) = (workspace.clone(), rows.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        moving
                            .update(cx, |this, cx| {
                                this.blame_hover_at(event.position, column, &hovered, cx)
                            })
                            .ok();
                    }
                });
                let clicked = workspace.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !column.contains(&event.position) {
                        return;
                    }
                    // Un clic sur l'infobulle, là où elle couvre la colonne, n'est pas un clic sur la ligne.
                    let covered = clicked
                        .update(cx, |this, _| {
                            this.blame_hover
                                .as_ref()
                                .is_some_and(|hover| hover.covers(event.position))
                        })
                        .unwrap_or(false);
                    if covered {
                        return;
                    }
                    let Some(row) = rows.iter().find(|r| {
                        event.position.y >= r.bounds.top() && event.position.y < r.bounds.bottom()
                    }) else {
                        return;
                    };
                    if row.blame.committed() {
                        let hash = row.blame.hash.clone();
                        clicked
                            .update(cx, |this, cx| this.reveal_commit(hash, window, cx))
                            .ok();
                    }
                });
            },
        )
        .w(px(COLUMN_WIDTH))
        .h_full()
        .flex_shrink_0()
    }

    pub(super) fn close_blame_hover(&mut self, cx: &mut Context<Self>) {
        self.blame_pending = None;
        if self.blame_hover.take().is_some() {
            cx.notify();
        }
    }

    /// La souris a bougé : ouvre, garde ou ferme l'infobulle selon qu'elle est sur une ligne, sur l'infobulle ou ailleurs.
    fn blame_hover_at(
        &mut self,
        position: Point<Pixels>,
        column: Bounds<Pixels>,
        rows: &[Row],
        cx: &mut Context<Self>,
    ) {
        if self
            .blame_hover
            .as_ref()
            .is_some_and(|h| h.covers(position))
        {
            self.blame_pending = None;
            return;
        }
        let hit = rows.iter().find(|r| {
            column.contains(&position)
                && position.y >= r.bounds.top()
                && position.y < r.bounds.bottom()
        });
        let Some(row) = hit.filter(|r| r.blame.committed()) else {
            return self.close_blame_hover(cx);
        };
        if self.blame_hover.as_ref().is_some_and(|h| h.row == row.row) {
            self.blame_pending = None;
            return;
        }
        if self.blame_pending.as_ref().is_some_and(|p| p.0 == row.row) {
            return;
        }
        let delay = if self.blame_hover.is_some() {
            SWITCH_DELAY
        } else {
            OPEN_DELAY
        };
        let row = row.clone();
        let index = row.row;
        let wait = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(delay))
                .await;
            this.update(cx, |this, cx| this.open_blame_hover(row, column, cx))
                .ok();
        });
        self.blame_pending = Some((index, wait));
    }

    fn open_blame_hover(&mut self, row: Row, column: Bounds<Pixels>, cx: &mut Context<Self>) {
        let Some(path) = self
            .tabs
            .get(self.active)
            .map(|t| t.document.path().to_path_buf())
        else {
            return;
        };
        let dir = path.parent().map(Path::to_path_buf);
        let hash = row.blame.hash.clone();
        let load = cx.spawn(async move |this, cx| {
            let message = cx
                .background_spawn(async move { git::commit_message(&dir?, &hash) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(hover) = &mut this.blame_hover {
                    hover.message = message;
                    cx.notify();
                }
            })
            .ok();
        });
        self.blame_hover = Some(BlameHover {
            path,
            row: row.row,
            blame: row.blame,
            message: None,
            column,
            line: row.bounds,
            shown: Default::default(),
            _load: load,
        });
        self.blame_pending = None;
        cx.notify();
    }

    /// L'infobulle du commit survolé, placée dans la zone du code (dont l'origine est celle de la colonne).
    pub(super) fn render_blame_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let hover = self.blame_hover.as_ref().filter(|hover| {
            self.annotate
                && self
                    .tabs
                    .get(self.active)
                    .is_some_and(|t| t.document.path() == hover.path)
        })?;
        let blame = &hover.blame;
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let body = hover.body().to_owned();
        let ago = git::ago(now() - blame.time);
        let (hash, copied, short) = (blame.hash.clone(), blame.hash.clone(), blame.commit.clone());
        let (below, room) = hover.side();
        let shown = hover.shown.clone();
        let header = h_flex()
            .gap_3()
            .px_3()
            .py_2p5()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .size(px(32.))
                    .justify_center()
                    .rounded_full()
                    .bg(gpui::hsla(
                        git::author_hue(&blame.author) / 360.0,
                        0.45,
                        0.42,
                        1.0,
                    ))
                    .text_color(gpui::white())
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(initials(&blame.author)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(blame.author.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(blame.email.clone()),
                    ),
            )
            .child(
                Button::new("blame-copy")
                    .icon(crate::appearance::icon("copy"))
                    .label(blame.commit.clone())
                    .xsmall()
                    .ghost()
                    .tooltip("Copier le hash du commit")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        this.report(format!("Hash {short} copié"), cx);
                    })),
            );
        let message = v_flex()
            .gap_1()
            .px_3()
            .py_2p5()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(blame.summary.clone()),
            )
            .when(!body.is_empty(), |d| {
                d.child(
                    div()
                        .max_h(px(96.))
                        .overflow_hidden()
                        .text_xs()
                        .text_color(muted)
                        .child(body),
                )
            });
        let footer = h_flex()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(border)
            .bg(theme.muted.opacity(0.4))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{} · {ago}", blame.date_long())),
            )
            .child(
                Button::new("blame-history")
                    .icon(crate::appearance::icon("git-commit-horizontal"))
                    .label("Voir dans l'historique")
                    .small()
                    .primary()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.reveal_commit(hash.clone(), window, cx)
                    })),
            );
        let popup = v_flex()
            .id("blame-popup")
            .absolute()
            .left(px(POPUP_LEFT))
            .w(px(POPUP_WIDTH))
            .max_h(room - px(4.))
            .overflow_hidden()
            .rounded(px(10.))
            .border_1()
            .border_color(border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_xl()
            .text_sm()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(message)
            .child(footer)
            // Retient la place prise, pour savoir si la souris est dessus.
            .child(
                canvas(move |bounds, _, _| shown.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            );
        Some(if below {
            popup.top(hover.line.bottom() - hover.column.top() + px(2.))
        } else {
            popup.bottom(hover.column.bottom() - hover.line.top() + px(2.))
        })
    }

    /// Ouvre l'historique Git sur la ligne du commit `hash`.
    pub(super) fn reveal_commit(
        &mut self,
        hash: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.blame_hover = None;
        self.blame_pending = None;
        if self.commit.is_none() {
            self.toggle_commit(window, cx);
        }
        if let Some((view, _)) = &self.commit {
            view.update(cx, |view, cx| view.reveal_commit(hash, cx));
        }
        cx.notify();
    }

    /// Le blâme de la ligne du curseur, s'il vient d'un commit.
    fn cursor_commit(&mut self, cx: &mut Context<Self>) -> Option<git::BlameLine> {
        let Some(tab) = self.tabs.get(self.active) else {
            self.report("Ouvrez un fichier suivi par Git", cx);
            return None;
        };
        let line = tab.editor.read(cx).cursor_position().line as usize;
        match tab.annotation.line(line) {
            Some(blame) if blame.committed() => Some(blame),
            Some(_) => {
                self.report("Cette ligne n'est pas encore dans un commit", cx);
                None
            }
            None => {
                self.report(
                    "Pas d'annotation pour ce fichier (est-il suivi par Git ?)",
                    cx,
                );
                None
            }
        }
    }

    /// Ouvre l'historique sur le commit qui a écrit la ligne du curseur.
    pub(super) fn show_line_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(blame) = self.cursor_commit(cx) {
            self.reveal_commit(blame.hash, window, cx);
        }
    }

    pub(super) fn copy_line_hash(&mut self, cx: &mut Context<Self>) {
        let Some(blame) = self.cursor_commit(cx) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(blame.hash.clone()));
        self.report(format!("Hash {} copié", blame.commit), cx);
    }

    /// Liste les blocs de lignes par commit du fichier ouvert ; en choisir un amène sur sa première ligne.
    pub(super) fn browse_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return self.report("Ouvrez un fichier suivi par Git", cx);
        };
        let Some(lines) = self.blame_details.get(tab.document.path()) else {
            return self.report(
                "Ce fichier n'a pas d'annotation (est-il suivi par Git ?)",
                cx,
            );
        };
        let now = now();
        let items: Vec<(String, String, String)> = git::blame_groups(lines)
            .into_iter()
            .map(|(first, last, line)| {
                let place = if first == last {
                    format!("ligne {first}")
                } else {
                    format!("lignes {first}–{last}")
                };
                let who = if line.committed() {
                    format!("{} · {}", line.author, git::ago(now - line.time))
                } else {
                    "Pas encore validé".to_owned()
                };
                let title = if line.committed() {
                    line.summary.clone()
                } else {
                    String::new()
                };
                let hash = if line.committed() {
                    format!("{}  ", line.commit)
                } else {
                    String::new()
                };
                (
                    first.to_string(),
                    format!("{place} · {who}  {title}"),
                    hash.trim().to_owned(),
                )
            })
            .collect();
        self.choose_from(
            GitChoice::BlameLine,
            "Aller au bloc de lignes d'un commit…",
            items,
            "Rien à annoter",
            window,
            cx,
        );
    }

    pub(super) fn open_annotation(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_line(key, window, cx);
    }
}
