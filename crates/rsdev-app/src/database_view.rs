//! La vue d'une base (SQLite ou PostgreSQL) : ses tables, une requête, le résultat en grille.
//! Lecture seule tant que le mode écriture n'est pas activé.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::database::{self, Grid, Source, Table};

use crate::appearance::icon;
use crate::diagram;

const COLUMN: f32 = 180.;

pub enum DatabaseEvent {
    Close,
}

pub struct DatabaseView {
    source: Source,
    tables: Vec<Table>,
    query: Entity<InputState>,
    grid: Grid,
    message: SharedString,
    /// Le mode écriture : sans lui, seules les lectures passent.
    writable: bool,
    /// La table affichée, si le résultat vient d'elle seule, et les colonnes de sa clé primaire.
    shown: Option<(Table, Vec<String>)>,
    /// La cellule en cours de modification : ligne, colonne.
    editing: Option<(usize, usize)>,
    cell: Entity<InputState>,
    /// La ligne choisie d'un clic, pour la supprimer.
    selected: Option<usize>,
    /// La suppression attend une seconde pression pour être confirmée.
    confirming: bool,
    /// Le formulaire d'une nouvelle ligne : un champ par colonne, vide = valeur par défaut.
    inserting: Option<Vec<Entity<InputState>>>,
    /// Les dernières requêtes tapées, la plus récente d'abord, pour les rejouer d'un clic.
    history: Vec<String>,
    history_open: bool,
    /// Le diagramme des relations, quand on l'a demandé : `None` tant qu'il n'est pas chargé.
    diagram: Option<diagram::Diagram>,
    show_diagram: bool,
    loading: Task<()>,
    keying: Task<()>,
    listing: Task<()>,
    _subscription: Subscription,
    _editing: Subscription,
}

impl EventEmitter<DatabaseEvent> for DatabaseView {}

impl DatabaseView {
    pub fn new(source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("SQL puis Entrée (écriture : activez le bouton)")
        });
        let subscription = cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let sql = this.query.read(cx).value().to_string();
                this.run_typed(sql, cx);
            }
        });
        let cell = cx.new(|cx| InputState::new(window, cx));
        let editing = cx.subscribe(&cell, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.apply_cell(cx);
            }
        });
        let mut this = Self {
            source,
            tables: Vec::new(),
            query,
            grid: Grid::default(),
            message: "Choisissez une table".into(),
            writable: false,
            shown: None,
            editing: None,
            cell,
            selected: None,
            confirming: false,
            inserting: None,
            history: Vec::new(),
            history_open: false,
            diagram: None,
            show_diagram: false,
            loading: Task::ready(()),
            keying: Task::ready(()),
            listing: Task::ready(()),
            _subscription: subscription,
            _editing: editing,
        };
        this.list(cx);
        this
    }

    /// Un serveur peut tarder à répondre : la liste arrive sans figer la fenêtre.
    fn list(&mut self, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let tables = cx.background_spawn(async move { source.tables() });
        self.listing = cx.spawn(async move |this, cx| {
            let tables = tables.await;
            this.update(cx, |this, cx| {
                match tables {
                    Ok(tables) => this.tables = tables,
                    Err(error) => this.message = error.into(),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn open_table(&mut self, table: Table, window: &mut Window, cx: &mut Context<Self>) {
        let sql = table.select.clone();
        self.query
            .update(cx, |input, cx| input.set_value(sql.clone(), window, cx));
        self.editing = None;
        self.selected = None;
        self.confirming = false;
        self.inserting = None;
        self.shown = Some((table.clone(), Vec::new()));
        self.run(sql, cx);
        // La clé primaire arrive à part : sans elle, la grille reste en lecture.
        let source = self.source.clone();
        let wanted = table.clone();
        let keys = cx.background_spawn(async move { source.primary_key(&wanted) });
        self.keying = cx.spawn(async move |this, cx| {
            let keys = keys.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                if let Some((shown, slot)) = &mut this.shown
                    && shown.ident == table.ident
                {
                    *slot = keys;
                    cx.notify();
                }
            })
            .ok();
        });
    }

    /// Une requête saisie à la main n'est plus la table : la grille n'est pas modifiable.
    fn run_typed(&mut self, sql: String, cx: &mut Context<Self>) {
        let trimmed = sql.trim();
        if !trimmed.is_empty() {
            self.history.retain(|old| old != trimmed);
            self.history.insert(0, trimmed.to_owned());
            self.history.truncate(20);
        }
        self.history_open = false;
        self.shown = None;
        self.editing = None;
        self.selected = None;
        self.confirming = false;
        self.inserting = None;
        self.run(sql, cx);
    }

    /// Écrit le résultat affiché dans un fichier choisi par l'utilisateur, en CSV ou en JSON.
    fn export(&mut self, json: bool, cx: &mut Context<Self>) {
        if self.grid.columns.is_empty() {
            self.message = "Rien à exporter : affichez d'abord une table ou un résultat".into();
            return cx.notify();
        }
        let (extension, content) = if json {
            ("json", self.grid.to_json())
        } else {
            ("csv", self.grid.to_csv())
        };
        let stem = self
            .shown
            .as_ref()
            .map_or("resultat", |(table, _)| table.name.as_str());
        let name = format!("{}.{extension}", stem.replace(['/', '\\', ' '], "_"));
        let dir = rsdev_core::platform::home().unwrap_or_else(|| ".".into());
        let picked = cx.prompt_for_new_path(&dir, Some(&name));
        let rows = self.grid.rows.len();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let message = match std::fs::write(&path, content) {
                Ok(()) => format!("{rows} ligne(s) écrites dans {}", path.display()),
                Err(error) => format!("Écriture impossible : {error}"),
            };
            this.update(cx, |this, cx| {
                this.message = message.into();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Importe un CSV choisi dans la table affichée : les titres doivent être ses colonnes, et tout est écrit d'un seul bloc.
    fn import_csv(&mut self, cx: &mut Context<Self>) {
        let Some((table, _)) = &self.shown else {
            self.message = "Choisissez d'abord la table où importer".into();
            return cx.notify();
        };
        if !self.writable {
            self.message = "Lecture seule : activez l'écriture pour importer".into();
            return cx.notify();
        }
        let (table, columns) = (table.clone(), self.grid.columns.clone());
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.first().cloned() else {
                return;
            };
            let sql = std::fs::read_to_string(&path)
                .map_err(|error| format!("Lecture impossible : {error}"))
                .and_then(|text| database::parse_csv(&text))
                .and_then(|(header, rows)| {
                    let count = rows.len();
                    database::import_sql(&table, &columns, &header, &rows).map(|sql| (sql, count))
                });
            this.update(cx, |this, cx| match sql {
                Ok((sql, count)) => {
                    this.change(sql, cx);
                    this.message = format!("Import de {count} ligne(s)…").into();
                }
                Err(error) => {
                    this.message = format!("Import refusé : {error}").into();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Affiche ou cache le diagramme des relations ; la première fois, lit les clés étrangères sans figer la fenêtre.
    fn toggle_diagram(&mut self, cx: &mut Context<Self>) {
        self.show_diagram = !self.show_diagram;
        if !self.show_diagram || self.diagram.is_some() {
            return cx.notify();
        }
        self.message = "Lecture des relations…".into();
        let source = self.source.clone();
        let loaded = cx.background_spawn(async move {
            let tables: Vec<String> = source.tables()?.into_iter().map(|t| t.name).collect();
            let relations = source.relations()?;
            Ok::<_, String>((tables, relations))
        });
        self.listing = cx.spawn(async move |this, cx| {
            let loaded = loaded.await;
            this.update(cx, |this, cx| {
                match loaded {
                    Ok((tables, relations)) => {
                        let placed = database::layout(&tables, &relations);
                        this.message =
                            format!("{} table(s), {} relation(s)", tables.len(), relations.len())
                                .into();
                        this.diagram = Some(diagram::Diagram { placed, relations });
                    }
                    Err(error) => {
                        this.show_diagram = false;
                        this.message = format!("Relations illisibles : {error}").into();
                    }
                }
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn begin_cell(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, keys)) = &self.shown else {
            self.message = "Cette grille vient d'une requête : seule une table s'édite".into();
            return cx.notify();
        };
        if !self.writable {
            self.message = "Lecture seule : activez l'écriture pour modifier une cellule".into();
            return cx.notify();
        }
        if keys.is_empty() {
            self.message = "Cette table n'a pas de clé primaire : modifiez-la en SQL".into();
            return cx.notify();
        }
        let value = self.grid.rows[row][column].clone();
        self.cell
            .update(cx, |input, cx| input.set_value(value, window, cx));
        self.cell.update(cx, |input, cx| input.focus(window, cx));
        self.editing = Some((row, column));
        cx.notify();
    }

    fn apply_cell(&mut self, cx: &mut Context<Self>) {
        let (Some((row, column)), Some((table, keys))) = (self.editing.take(), self.shown.clone())
        else {
            return;
        };
        let value = self.cell.read(cx).value().to_string();
        if self.grid.rows[row][column] == value {
            return cx.notify();
        }
        let sql = match database::update_cell(
            &table,
            &self.grid.columns,
            &self.grid.rows[row],
            &keys,
            column,
            &value,
        ) {
            Ok(sql) => sql,
            Err(error) => {
                self.message = error.into();
                return cx.notify();
            }
        };
        self.change(sql, cx);
    }

    /// Écrit, puis recharge la table affichée.
    fn change(&mut self, sql: String, cx: &mut Context<Self>) {
        let Some((table, _)) = &self.shown else {
            return;
        };
        let source = self.source.clone();
        let select = table.select.clone();
        self.message = "Écriture en cours…".into();
        cx.notify();
        let result = cx.background_spawn(async move {
            let done = source.execute(&sql)?;
            Ok::<_, String>((done, source.query(&select)?))
        });
        self.loading = cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok((done, grid)) => {
                        this.message = done.into();
                        this.grid = grid;
                    }
                    Err(error) => this.message = format!("Rien n'a été modifié : {error}").into(),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn run(&mut self, sql: String, cx: &mut Context<Self>) {
        let source = self.source.clone();
        if !source.is_document_store() && !database::is_read(&sql) {
            if !self.writable {
                self.message = "Lecture seule : activez l'écriture pour modifier la base".into();
                cx.notify();
                return;
            }
            return self.write(sql, cx);
        }
        self.message = "Requête en cours…".into();
        cx.notify();
        let result = cx.background_spawn(async move { source.query(&sql) });
        self.loading = cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(grid) => {
                        this.message = if grid.truncated {
                            format!("Les {} premières lignes", grid.rows.len()).into()
                        } else {
                            format!("{} ligne(s)", grid.rows.len()).into()
                        };
                        this.grid = grid;
                    }
                    Err(error) => {
                        this.grid = Grid::default();
                        this.message = error.into();
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    /// Une écriture, puis la liste des tables (une table a pu naître ou disparaître).
    fn write(&mut self, sql: String, cx: &mut Context<Self>) {
        let source = self.source.clone();
        self.message = "Écriture en cours…".into();
        cx.notify();
        let result = cx.background_spawn(async move { source.execute(&sql) });
        self.loading = cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                this.message = match result {
                    Ok(done) => {
                        this.grid = Grid::default();
                        this.list(cx);
                        done.into()
                    }
                    Err(error) => format!("Rien n'a été modifié : {error}").into(),
                };
                cx.notify();
            })
            .ok();
        });
    }

    /// Les actions sur les lignes ne valent que pour une table qui s'écrit.
    fn can_write(&self) -> bool {
        self.writable && self.shown.is_some()
    }

    fn begin_insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_write() {
            self.message = "Choisissez une table et activez l'écriture".into();
            return cx.notify();
        }
        let inputs = self
            .grid
            .columns
            .iter()
            .map(|name| {
                let name = name.clone();
                cx.new(|cx| InputState::new(window, cx).placeholder(name))
            })
            .collect();
        self.inserting = Some(inputs);
        self.editing = None;
        cx.notify();
    }

    fn apply_insert(&mut self, cx: &mut Context<Self>) {
        let (Some(inputs), Some((table, _))) = (self.inserting.take(), self.shown.clone()) else {
            return;
        };
        let values: Vec<Option<String>> = inputs
            .iter()
            .map(|input| {
                let value = input.read(cx).value().to_string();
                (!value.is_empty()).then_some(value)
            })
            .collect();
        let sql = database::insert_row(&table, &self.grid.columns, &values);
        self.change(sql, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let (Some(row), Some((table, keys))) = (self.selected, self.shown.clone()) else {
            self.message = "Cliquez d'abord sur la ligne à supprimer".into();
            return cx.notify();
        };
        if !self.confirming {
            self.confirming = true;
            self.message =
                "Supprimer cette ligne ? Appuyez de nouveau sur le bouton pour confirmer".into();
            return cx.notify();
        }
        self.confirming = false;
        self.selected = None;
        match database::delete_row(&table, &self.grid.columns, &self.grid.rows[row], &keys) {
            Ok(sql) => self.change(sql, cx),
            Err(error) => {
                self.message = error.into();
                cx.notify();
            }
        }
    }

    fn row(cells: &[String]) -> Div {
        h_flex().flex_shrink_0().children(cells.iter().map(|cell| {
            div()
                .w(px(COLUMN))
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .truncate()
                .child(cell.replace('\n', "⏎"))
        }))
    }
}

impl Render for DatabaseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let history = self.history_open.then(|| self.history.clone());
        let name = self.source.name();
        let tables = v_flex()
            .id("tables")
            .w(px(220.))
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .children(self.tables.iter().enumerate().map(|(ix, table)| {
                let chosen = table.clone();
                h_flex()
                    .id(("table", ix))
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .hover(|d| d.bg(cx.theme().accent))
                    .child(icon("table").small())
                    .child(table.name.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_table(chosen.clone(), window, cx)
                    }))
            }));
        let width = px(COLUMN * self.grid.columns.len() as f32);
        let results = div()
            .id("grid-x")
            .flex_1()
            .min_h_0()
            .overflow_x_scroll()
            .child(
                v_flex()
                    .h_full()
                    .min_w(width)
                    .child(
                        Self::row(&self.grid.columns)
                            .font_weight(FontWeight::SEMIBOLD)
                            .border_b_1()
                            .border_color(cx.theme().border),
                    )
                    .child(
                        v_flex()
                            .id("grid-rows")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(self.grid.rows.iter().enumerate().map(|(ix, row)| {
                                let editing = self.editing;
                                let chosen = self.selected == Some(ix);
                                h_flex()
                                    .flex_shrink_0()
                                    .when(ix % 2 == 1, |d| d.bg(cx.theme().secondary))
                                    .when(chosen, |d| d.bg(cx.theme().selection))
                                    .children(row.iter().enumerate().map(|(column, cell)| {
                                        div()
                                            .id(("cell", ix * 1000 + column))
                                            .w(px(COLUMN))
                                            .flex_shrink_0()
                                            .px_2()
                                            .py_0p5()
                                            .truncate()
                                            .when(editing == Some((ix, column)), |d| {
                                                d.bg(cx.theme().accent)
                                            })
                                            .child(cell.replace('\n', "⏎"))
                                            .on_click(cx.listener(
                                                move |this, event: &ClickEvent, window, cx| {
                                                    this.selected = Some(ix);
                                                    this.confirming = false;
                                                    if event.click_count() == 2 {
                                                        this.begin_cell(ix, column, window, cx);
                                                    }
                                                    cx.notify();
                                                },
                                            ))
                                    }))
                            })),
                    ),
            );
        v_flex()
            .size_full()
            .text_sm()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .p_2()
                    .gap_2()
                    .child(icon("database").small())
                    .child(name)
                    .child(
                        Button::new("writable")
                            .icon(icon(if self.writable { "lock-open" } else { "lock" }))
                            .label(if self.writable {
                                "Écriture activée"
                            } else {
                                "Lecture seule"
                            })
                            .xsmall()
                            .when(self.writable, |b| b.danger())
                            .when(!self.writable, |b| b.ghost())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.writable = !this.writable;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().child(Input::new(&self.query).small()))
                    .child(
                        Button::new("history")
                            .icon(icon("clock-arrow-left"))
                            .tooltip("Dernières requêtes")
                            .xsmall()
                            .ghost()
                            .when(self.history_open, |b| b.primary())
                            .disabled(self.history.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history_open = !this.history_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("diagram")
                            .icon(icon("network"))
                            .label("Diagramme")
                            .tooltip("Les tables et leurs clés étrangères")
                            .xsmall()
                            .ghost()
                            .when(self.show_diagram, |b| b.primary())
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_diagram(cx))),
                    )
                    .child(
                        Button::new("import-csv")
                            .icon(icon("file-spreadsheet"))
                            .label("Importer")
                            .tooltip("Importer un CSV dans la table affichée (écriture activée)")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.import_csv(cx))),
                    )
                    .child(
                        Button::new("export-csv")
                            .icon(icon("file-spreadsheet"))
                            .label("CSV")
                            .tooltip("Exporter le résultat en CSV")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.export(false, cx))),
                    )
                    .child(
                        Button::new("export-json")
                            .icon(icon("braces"))
                            .label("JSON")
                            .tooltip("Exporter le résultat en JSON")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.export(true, cx))),
                    )
                    .child(
                        Button::new("close-database")
                            .label("Fermer")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DatabaseEvent::Close))),
                    ),
            )
            .children(history.map(|queries| {
                v_flex()
                    .flex_shrink_0()
                    .max_h(px(180.))
                    .overflow_y_hidden()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .children(queries.into_iter().enumerate().map(|(ix, sql)| {
                        let shown = sql.replace('\n', " ");
                        div()
                            .id(("past", ix))
                            .px_3()
                            .py_1()
                            .truncate()
                            .cursor_pointer()
                            .text_color(cx.theme().muted_foreground)
                            .hover(|d| d.bg(cx.theme().list_hover).text_color(cx.theme().foreground))
                            .child(shown)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.history_open = false;
                                this.query.update(cx, |query, cx| query.set_value(sql.clone(), window, cx));
                                cx.notify();
                            }))
                    }))
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(tables)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(if self.show_diagram {
                                match &self.diagram {
                                    Some(d) if !d.placed.is_empty() => {
                                        diagram::render(d, cx).into_any_element()
                                    }
                                    Some(_) => crate::widgets::empty_state(
                                        "network",
                                        "Aucune table",
                                        "Cette base n'a pas de table à dessiner.",
                                        cx,
                                    )
                                    .into_any_element(),
                                    None => div().into_any_element(),
                                }
                            } else if self.shown.is_none() && self.grid.columns.is_empty() {
                                crate::widgets::empty_state(
                                    "table",
                                    "Choisissez une table",
                                    "Cliquez une table à gauche pour voir ses lignes, ou écrivez une requête SQL en haut puis Entrée.",
                                    cx,
                                )
                                .into_any_element()
                            } else {
                                results.into_any_element()
                            })
                            .when_some(self.editing.map(|(_, column)| column), |d, column| {
                                d.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .p_2()
                                        .gap_2()
                                        .border_t_1()
                                        .border_color(cx.theme().border)
                                        .child(div().text_xs().child(format!(
                                                "{} =",
                                                self.grid
                                                    .columns
                                                    .get(column)
                                                    .cloned()
                                                    .unwrap_or_default()
                                            )))
                                        .child(div().flex_1().child(Input::new(&self.cell).small()))
                                        .child(
                                            Button::new("apply-cell")
                                                .label("Appliquer")
                                                .xsmall()
                                                .primary()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.apply_cell(cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("cancel-cell")
                                                .label("Annuler")
                                                .xsmall()
                                                .ghost()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.editing = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .when_some(self.inserting.clone(), |d, inputs| {
                                d.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .p_2()
                                        .gap_2()
                                        .border_t_1()
                                        .border_color(cx.theme().border)
                                        .child(
                                            div()
                                                .id("insert-fields")
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_x_scroll()
                                                .child(h_flex().children(inputs.iter().map(
                                                    |input| {
                                                        div()
                                                            .w(px(COLUMN))
                                                            .flex_shrink_0()
                                                            .pr_1()
                                                            .child(Input::new(input).small())
                                                    },
                                                ))),
                                        )
                                        .child(
                                            Button::new("apply-insert")
                                                .label("Insérer")
                                                .xsmall()
                                                .primary()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.apply_insert(cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("cancel-insert")
                                                .label("Annuler")
                                                .xsmall()
                                                .ghost()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.inserting = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .px_2()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(div().flex_1().child(self.message.clone()))
                                    .when(self.can_write(), |d| {
                                        d.child(
                                            Button::new("add-row")
                                                .label("Ajouter une ligne")
                                                .xsmall()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.begin_insert(window, cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("delete-row")
                                                .label(if self.confirming {
                                                    "Confirmer la suppression"
                                                } else {
                                                    "Supprimer la ligne"
                                                })
                                                .xsmall()
                                                .when(self.confirming, |b| b.danger())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.delete_selected(cx)
                                                })),
                                        )
                                    }),
                            ),
                    ),
            )
    }
}
