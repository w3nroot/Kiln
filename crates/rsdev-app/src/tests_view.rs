//! La fenêtre Tests : les résultats en arbre, la sortie du test choisi et la relance.

use std::{collections::BTreeMap, path::PathBuf};

use futures::StreamExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rsdev_core::{
    task::{self, Output, Running},
    testing::{self, Report, Status, Test},
};

use crate::appearance::icon;

pub enum TestsEvent {
    /// Aller à un emplacement (ligne et colonne à partir de 0).
    Open(PathBuf, (u32, u32)),
    /// Retrouver la fonction d'un test dans le projet.
    Find(String),
    /// Relancer (après enregistrement) les tests filtrés.
    Run(Vec<String>),
    Finished,
}

#[derive(Default)]
pub struct Tests {
    dir: PathBuf,
    report: Report,
    /// La sortie brute, montrée tant qu'aucun test n'est choisi (erreurs de compilation).
    log: Vec<SharedString>,
    selected: Option<usize>,
    running: Option<Running>,
    reading: Option<Task<()>>,
    exit: Option<i32>,
}

impl EventEmitter<TestsEvent> for Tests {}

fn glyph(status: Status, cx: &App) -> gpui_kit::component::Icon {
    match status {
        Status::Passed => icon("circle-check").text_color(cx.theme().success),
        Status::Failed => icon("circle-x").text_color(cx.theme().danger),
        Status::Ignored => icon("circle-slash").text_color(cx.theme().muted_foreground),
    }
}

impl Tests {
    pub fn set_project(&mut self, dir: PathBuf) {
        *self = Self {
            dir,
            ..Self::default()
        };
    }

    /// Le dossier des derniers tests lancés.
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    pub fn run_in(&mut self, dir: PathBuf, filter: &[String], cx: &mut Context<Self>) {
        self.dir = dir;
        self.run(filter, cx);
    }

    fn run(&mut self, filter: &[String], cx: &mut Context<Self>) {
        let filter: Vec<&str> = filter.iter().map(String::as_str).collect();
        let command = testing::command(&filter);
        self.reading = None;
        self.running = None;
        self.report = Report::default();
        self.log = vec![format!("$ {}", command.label).into()];
        self.selected = None;
        self.exit = None;
        match task::run(&command, &self.dir) {
            Err(error) => self
                .log
                .push(format!("Impossible de lancer cargo : {error}").into()),
            Ok((running, mut output)) => {
                self.running = Some(running);
                self.reading = Some(cx.spawn(async move |this, cx| {
                    while let Some(output) = output.next().await {
                        let updated = this.update(cx, |this, cx| {
                            this.receive(output, cx);
                            cx.notify();
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                }));
            }
        }
        cx.notify();
    }

    fn receive(&mut self, output: Output, cx: &mut Context<Self>) {
        match output {
            Output::Line(line) => {
                self.report.feed(&line);
                if self.log.len() < 2_000 {
                    self.log.push(line.into());
                }
            }
            Output::Exit(code) => {
                self.running = None;
                self.exit = code;
                // Le premier échec est montré d'office.
                self.selected = self.selected.or_else(|| {
                    self.report
                        .tests
                        .iter()
                        .position(|t| t.status == Status::Failed)
                });
                cx.emit(TestsEvent::Finished);
            }
        }
    }

    fn summary(&self) -> String {
        let passed = self.report.count(Status::Passed);
        let failed = self.report.count(Status::Failed);
        let ignored = self.report.count(Status::Ignored);
        if self.running.is_some() {
            return format!("Tests en cours… {passed} réussi(s), {failed} échec(s)");
        }
        match (self.report.tests.is_empty(), self.exit) {
            (true, Some(0)) => "Aucun test".into(),
            (true, Some(_)) => "La compilation a échoué".into(),
            (true, None) => "Aucun test lancé".into(),
            _ => format!("{passed} réussi(s), {failed} échec(s), {ignored} ignoré(s)"),
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = Some(ix);
        if let Some(test) = self.report.tests.get(ix) {
            match test.failure_location() {
                Some((path, line, column)) if self.dir.join(path).is_file() => {
                    cx.emit(TestsEvent::Open(
                        self.dir.join(path),
                        (line.saturating_sub(1), column.saturating_sub(1)),
                    ));
                }
                _ => cx.emit(TestsEvent::Find(test.split().1.to_owned())),
            }
        }
        cx.notify();
    }

    fn row(&self, ix: usize, test: &Test, cx: &mut Context<Self>) -> AnyElement {
        let (_, name) = test.split();
        let full = test.name.clone();
        h_flex()
            .id(("test", ix))
            .group("test")
            .h(px(24.))
            .flex_shrink_0()
            .pl_6()
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .hover(|d| d.bg(cx.theme().accent))
            .when(self.selected == Some(ix), |d| d.bg(cx.theme().list_active))
            .child(glyph(test.status, cx).small())
            .child(div().flex_1().truncate().child(name.to_owned()))
            .child(
                div()
                    .invisible()
                    .group_hover("test", |d| d.visible())
                    .child(
                        Button::new(("rerun", ix))
                            .icon(icon("play"))
                            .ghost()
                            .xsmall()
                            .tooltip("Relancer ce test")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(TestsEvent::Run(vec![full.clone(), "--exact".into()]));
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
            .into_any_element()
    }
}

impl Render for Tests {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failed: Vec<String> = self
            .report
            .tests
            .iter()
            .filter(|t| t.status == Status::Failed)
            .map(|t| t.name.clone())
            .collect();
        let bar_color = if !failed.is_empty() || matches!(self.exit, Some(c) if c != 0) {
            cx.theme().danger
        } else {
            cx.theme().success
        };
        let toolbar = h_flex()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("all")
                    .icon(icon("play"))
                    .label("Tout lancer")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TestsEvent::Run(Vec::new())))),
            )
            .child(
                Button::new("failed")
                    .icon(icon("rotate-ccw"))
                    .label("Relancer les échecs")
                    .xsmall()
                    .ghost()
                    .disabled(failed.is_empty())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let mut filter = failed.clone();
                        filter.push("--exact".into());
                        cx.emit(TestsEvent::Run(filter));
                    })),
            )
            .child(
                Button::new("stop-tests")
                    .icon(icon("square"))
                    .label("Arrêter")
                    .xsmall()
                    .ghost()
                    .disabled(self.running.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reading = None;
                        this.running = None;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .when(!self.report.tests.is_empty(), |d| {
                d.child(div().size(px(8.)).rounded_full().bg(bar_color))
            })
            .child(div().text_xs().child(self.summary()));

        let mut modules: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (ix, test) in self.report.tests.iter().enumerate() {
            modules.entry(test.split().0).or_default().push(ix);
        }
        let mut rows = Vec::new();
        for (module, tests) in modules {
            let worst = if tests
                .iter()
                .any(|&ix| self.report.tests[ix].status == Status::Failed)
            {
                Status::Failed
            } else {
                Status::Passed
            };
            rows.push(
                h_flex()
                    .h(px(24.))
                    .flex_shrink_0()
                    .px_1()
                    .gap_1p5()
                    .child(icon("chevron-down").xsmall())
                    .child(glyph(worst, cx).small())
                    .child(if module.is_empty() {
                        "(racine)".to_owned()
                    } else {
                        module.to_owned()
                    })
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(tests.len().to_string()),
                    )
                    .into_any_element(),
            );
            for ix in tests {
                let test = &self.report.tests[ix];
                rows.push(self.row(ix, test, cx));
            }
        }

        let output: Vec<SharedString> = match self.selected.and_then(|i| self.report.tests.get(i)) {
            Some(test) if test.output.is_empty() => vec![
                test.name.clone().into(),
                match test.status {
                    Status::Passed => "Test réussi.",
                    Status::Failed => "Échec sans sortie.",
                    Status::Ignored => "Test ignoré.",
                }
                .into(),
            ],
            Some(test) => test.output.iter().map(|l| l.clone().into()).collect(),
            None => self.log.clone(),
        };
        let link = cx.theme().link;
        let output = v_flex()
            .id("test-output")
            .size_full()
            .overflow_scroll()
            .px_3()
            .py_1()
            .font_family("Menlo")
            .text_xs()
            .children(output.into_iter().enumerate().map(|(ix, line)| {
                let target = task::location(&line).and_then(|(path, row, column)| {
                    let path = self.dir.join(path);
                    path.is_file()
                        .then(|| (path, (row.saturating_sub(1), column.saturating_sub(1))))
                });
                div()
                    .id(("out", ix))
                    .min_h(px(18.))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(line)
                    .when_some(target, |d, (path, at)| {
                        d.text_color(link).cursor_pointer().on_click(cx.listener(
                            move |_, _, _, cx| cx.emit(TestsEvent::Open(path.clone(), at)),
                        ))
                    })
            }));

        // Rien n'a encore tourné : une invitation plutôt que deux zones blanches.
        if self.report.tests.is_empty() && self.log.is_empty() && self.running.is_none() {
            return v_flex().size_full().text_sm().child(toolbar).child(
                div().flex_1().min_h_0().child(crate::widgets::empty_state(
                    "flask-conical",
                    "Aucun test lancé",
                    "Cliquez sur « Tout lancer » : les résultats s'affichent ici, test par test, avec leur sortie.",
                    cx,
                )),
            );
        }
        v_flex().size_full().text_sm().child(toolbar).child(
            h_flex()
                .flex_1()
                .min_h_0()
                .child(
                    v_flex()
                        .id("test-tree")
                        .w(px(340.))
                        .h_full()
                        .flex_shrink_0()
                        .overflow_y_scroll()
                        .p_1()
                        .border_r_1()
                        .border_color(cx.theme().border)
                        .children(rows),
                )
                .child(div().flex_1().min_w_0().h_full().child(output)),
        )
    }
}
