//! Se déplacer dans le code : retour et avance, symboles, problèmes.

use lsp_types::{DiagnosticSeverity, DocumentSymbol, DocumentSymbolResponse, SymbolInformation};
use rsdev_core::search::Match;

use super::*;

const HISTORY: usize = 100;

type Place = (PathBuf, (u32, u32));

#[derive(Default)]
pub(super) struct History {
    back: Vec<Place>,
    forward: Vec<Place>,
}

impl History {
    fn push(stack: &mut Vec<Place>, place: Place) {
        if stack.last() != Some(&place) {
            stack.push(place);
        }
        if stack.len() > HISTORY {
            stack.remove(0);
        }
    }
}

impl Workspace {
    fn here(&self, cx: &App) -> Option<Place> {
        let tab = self.tabs.get(self.active)?;
        let at = tab.editor.read(cx).cursor_position();
        Some((tab.document.path().to_path_buf(), (at.line, at.character)))
    }

    /// À appeler avant un saut : le point de départ devient la destination du retour.
    pub(super) fn remember(&mut self, cx: &App) {
        if let Some(place) = self.here(cx) {
            History::push(&mut self.history.back, place);
            self.history.forward.clear();
        }
    }

    pub(crate) fn go(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let place = if back {
            self.history.back.pop()
        } else {
            self.history.forward.pop()
        };
        let Some((path, at)) = place else {
            return;
        };
        if let Some(here) = self.here(cx) {
            let other = if back {
                &mut self.history.forward
            } else {
                &mut self.history.back
            };
            History::push(other, here);
        }
        self.move_to(path, Some(at), window, cx);
    }

    /// La liste des symboles du fichier actif, que la saisie filtre.
    pub(super) fn file_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, uri, _)) = self.cursor_target(cx) else {
            return;
        };
        let path = self.tabs[self.active].document.path().to_path_buf();
        let params = json!({"textDocument": {"uri": uri}});
        self.ask(
            "textDocument/documentSymbol",
            params,
            window,
            cx,
            move |this, symbols: Option<DocumentSymbolResponse>, window, cx| {
                let mut matches = Vec::new();
                match symbols {
                    Some(DocumentSymbolResponse::Nested(symbols)) => {
                        outline(&path, &symbols, 0, &mut matches)
                    }
                    Some(DocumentSymbolResponse::Flat(symbols)) => {
                        matches.extend(symbols.into_iter().map(|s| Match {
                            path: path.clone(),
                            line: s.location.range.start.line,
                            column: s.location.range.start.character,
                            text: s.name,
                        }))
                    }
                    None => {}
                }
                if matches.is_empty() {
                    return this.report("Aucun symbole dans ce fichier", cx);
                }
                this.show_palette(Palette::usages, matches, window, cx);
            },
        );
    }

    /// Le serveur du fichier actif, sinon le premier prêt.
    fn symbol_server(&self) -> Option<&Server> {
        self.tabs
            .get(self.active)
            .and_then(|t| self.server_for(t.document.path()))
            .filter(|s| s.ready)
            .or_else(|| self.servers.values().find(|s| s.ready))
    }

    /// Cherche un symbole dans le projet à chaque frappe.
    pub(super) fn query_symbols(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(server) = self.symbol_server() else {
            return;
        };
        let Some(palette) = self.palette() else {
            return;
        };
        // Le « # » demande à rust-analyzer tous les symboles, pas seulement les types.
        let query = match server.spec.name {
            "rust-analyzer" => format!("{query}#"),
            _ => query.to_owned(),
        };
        let response = server
            .client
            .request("workspace/symbol", json!({"query": query}));
        // Remplacer la tâche abandonne la réponse à une saisie dépassée.
        self.symbols = cx.spawn(async move |_, cx| {
            let Ok(Ok(value)) = response.await else {
                return;
            };
            let found: Vec<SymbolInformation> = serde_json::from_value(value).unwrap_or_default();
            let matches = found
                .into_iter()
                .filter_map(|symbol| {
                    let start = symbol.location.range.start;
                    Some(Match {
                        path: uri::to_path(symbol.location.uri.as_str())?,
                        line: start.line,
                        column: start.character,
                        text: symbol.name,
                    })
                })
                .collect();
            palette.update(cx, |palette, cx| palette.set_matches(matches, cx));
        });
    }

    pub(super) fn open_symbols(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.symbol_server().is_none() {
            return self.report("Aucun serveur de langage prêt", cx);
        }
        self.open_palette(Mode::Symbols, window, cx);
    }

    pub(super) fn toggle_problems(&mut self, cx: &mut Context<Self>) {
        self.panel = match self.panel {
            Some(Panel::Problems) => None,
            _ => Some(Panel::Problems),
        };
        cx.notify();
    }

    /// Les diagnostics de tout le projet, les erreurs d'abord.
    pub(super) fn render_problems(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut problems: Vec<_> = self
            .servers
            .values()
            .flat_map(|s| &s.diagnostics)
            .chain(&self.lint)
            .flat_map(|(path, list)| list.iter().map(move |d| (path, d)))
            .filter(|(_, d)| {
                matches!(
                    d.severity,
                    Some(DiagnosticSeverity::ERROR | DiagnosticSeverity::WARNING)
                )
            })
            .collect();
        problems.sort_by_key(|(path, d)| {
            (
                d.severity != Some(DiagnosticSeverity::ERROR),
                (*path).clone(),
                d.range.start.line,
            )
        });
        let empty = problems.is_empty();
        let rows = problems.into_iter().enumerate().map(|(ix, (path, d))| {
            let color = if d.severity == Some(DiagnosticSeverity::ERROR) {
                cx.theme().danger
            } else {
                cx.theme().warning
            };
            let start = d.range.start;
            let shown = self
                .root
                .as_ref()
                .and_then(|root| path.strip_prefix(root).ok())
                .unwrap_or(path);
            let place = format!("{}:{}", shown.display(), start.line + 1);
            let path = path.clone();
            h_flex()
                .id(("problem", ix))
                .px_3()
                .py_0p5()
                .gap_3()
                .hover(|d| d.bg(cx.theme().accent))
                .child(div().text_color(color).child("●"))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(d.message.lines().next().unwrap_or_default().to_owned()),
                )
                .child(div().text_color(cx.theme().muted_foreground).child(place))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_at(
                        path.clone(),
                        Some((start.line, start.character)),
                        window,
                        cx,
                    )
                }))
        });
        v_flex()
            .id("problems")
            .size_full()
            .overflow_y_scroll()
            .text_sm()
            .when(empty, |d| {
                d.child(crate::widgets::empty_state(
                    "circle-check",
                    "Aucun problème",
                    "Ni le serveur de langage ni le linter n'ont de reproche à faire.",
                    cx,
                ))
            })
            .children(rows)
            .into_any_element()
    }
}

/// Aplatit l'arbre des symboles, les enfants en retrait.
fn outline(path: &Path, symbols: &[DocumentSymbol], depth: usize, out: &mut Vec<Match>) {
    for symbol in symbols {
        let start = symbol.selection_range.start;
        out.push(Match {
            path: path.to_path_buf(),
            line: start.line,
            column: start.character,
            text: format!("{}{}", "    ".repeat(depth), symbol.name),
        });
        outline(
            path,
            symbol.children.as_deref().unwrap_or_default(),
            depth + 1,
            out,
        );
    }
}
