//! Ce que le serveur de langage sait de la forme du code : élargir la sélection et situer le curseur.

use std::ops::Range;

use gpui_kit::component::{Rope, RopeExt as _};
use lsp_types::{DocumentSymbol, DocumentSymbolResponse, SelectionRange};
use rsdev_core::selection;

use super::*;

/// Les sélections à retrouver en rétrécissant, et le fichier où elles valent.
#[derive(Default)]
pub(super) struct Selections {
    path: PathBuf,
    previous: Vec<Range<usize>>,
    /// La sélection posée au dernier élargissement : si elle a changé, la pile ne vaut plus.
    current: Range<usize>,
}

impl Workspace {
    pub(super) fn expand_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, uri, _)) = self.cursor_target(cx) else {
            return;
        };
        let tab = &self.tabs[self.active];
        let (editor, path) = (tab.editor.clone(), tab.document.path().to_path_buf());
        let (text, selected) = {
            let editor = editor.read(cx);
            (editor.text().clone(), editor.selected_range())
        };
        let position = text.offset_to_position(selected.start);
        let params = json!({"textDocument": {"uri": uri}, "positions": [position]});
        self.ask(
            "textDocument/selectionRange",
            params,
            window,
            cx,
            move |this, found: Option<Vec<SelectionRange>>, _, cx| {
                // La réponse ne vaut que pour le texte et la sélection de la demande.
                if editor.read(cx).selected_range() != selected || editor.read(cx).text() != &text {
                    return;
                }
                let ranges = offsets(found.into_iter().flatten().next(), &text);
                let Some(wider) = selection::expand(&ranges, &selected) else {
                    return;
                };
                let stack = &mut this.selections;
                if stack.path != path || stack.current != selected {
                    stack.previous.clear();
                }
                stack.path = path.clone();
                stack.previous.push(selected.clone());
                stack.current = wider.clone();
                editor.update(cx, |editor, cx| editor.set_selected_range(wider, cx));
            },
        );
    }

    pub(super) fn shrink_selection(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let stack = &mut self.selections;
        if stack.path != tab.document.path()
            || stack.current != tab.editor.read(cx).selected_range()
        {
            return;
        }
        if let Some(range) = stack.previous.pop() {
            stack.current = range.clone();
            tab.editor
                .update(cx, |editor, cx| editor.set_selected_range(range, cx));
        }
    }

    /// Redemande les symboles d'un fichier, pour le fil d'Ariane.
    pub(super) fn load_outline(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(server) = self.server_for(&path).filter(|s| s.ready) else {
            return;
        };
        let response = server.client.request(
            "textDocument/documentSymbol",
            json!({"textDocument": {"uri": uri::from_path(&path)}}),
        );
        // Remplacer la tâche abandonne la réponse à un texte dépassé.
        self.outlining = cx.spawn(async move |this, cx| {
            let Ok(Ok(value)) = response.await else {
                return;
            };
            let Ok(Some(DocumentSymbolResponse::Nested(symbols))) = serde_json::from_value(value)
            else {
                return;
            };
            this.update(cx, |this, cx| {
                this.outlines.insert(path, symbols);
                cx.notify();
            })
            .ok();
        });
    }

    /// Les symboles qui entourent le curseur dans le fichier actif.
    pub(super) fn symbols_here(&self, path: &Path, cx: &App) -> Vec<String> {
        let symbols: &[DocumentSymbol] = self.outlines.get(path).map_or(&[], Vec::as_slice);
        let Some(tab) = self.tabs.get(self.active) else {
            return Vec::new();
        };
        rsdev_core::outline::enclosing(symbols, tab.editor.read(cx).cursor_position())
    }
}

/// La chaîne des plages, de l'intérieur vers l'extérieur, en octets.
fn offsets(mut range: Option<SelectionRange>, text: &Rope) -> Vec<Range<usize>> {
    let mut all = Vec::new();
    while let Some(found) = range {
        all.push(
            text.position_to_offset(&found.range.start)..text.position_to_offset(&found.range.end),
        );
        range = found.parent.map(|parent| *parent);
    }
    all
}
