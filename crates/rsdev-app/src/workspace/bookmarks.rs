//! Les marque-pages : des lignes à retrouver, gardées d'une session à l'autre.

use rsdev_core::{lines, search::Match};

use super::*;

impl Workspace {
    pub(super) fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = tab.document.path().to_path_buf();
        let line = tab.editor.read(cx).cursor_position().line;
        let lines = self.bookmarks.entry(path).or_default();
        let added = lines.insert(line);
        if !added {
            lines.remove(&line);
        }
        let verb = if added { "ajouté" } else { "retiré" };
        self.report(format!("Marque-page {verb} ligne {}", line + 1), cx);
        self.persist(cx);
    }

    fn bookmarked(&self, cx: &App) -> Vec<Match> {
        let mut found = Vec::new();
        for (path, lines) in &self.bookmarks {
            let text = match self.tabs.iter().find(|t| t.document.path() == path) {
                Some(tab) => tab.editor.read(cx).value().to_string(),
                None => std::fs::read_to_string(path).unwrap_or_default(),
            };
            for &line in lines {
                // Une ligne disparue ne se montre pas.
                if let Some(content) = text.lines().nth(line as usize) {
                    found.push(Match {
                        path: path.clone(),
                        line,
                        column: 0,
                        text: content.trim().to_owned(),
                    });
                }
            }
        }
        found
    }

    pub(super) fn show_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.bookmarked(cx);
        if found.is_empty() {
            return self.report("Aucun marque-page : F3 en pose un", cx);
        }
        self.show_palette(Palette::usages, found, window, cx);
    }
}

impl Workspace {
    /// Points d'arrêt et marque-pages suivent les lignes insérées ou retirées au-dessus d'eux.
    pub(super) fn follow_lines(&mut self, ix: usize, text: SharedString, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(ix) else {
            return;
        };
        let before = std::mem::replace(&mut tab.text, text);
        let path = tab.document.path().to_path_buf();
        let marked = [&self.breakpoints, &self.bookmarks]
            .iter()
            .any(|m| m.get(&path).is_some_and(|l| !l.is_empty()));
        if !marked {
            return;
        }
        let Some(shift) = lines::Shift::between(&before, &self.tabs[ix].text) else {
            return;
        };
        let mut moved = false;
        for map in [&mut self.breakpoints, &mut self.bookmarks] {
            if let Some(lines) = map.get_mut(&path) {
                let next = lines.iter().map(|&l| shift.apply(l)).collect();
                moved |= *lines != next;
                *lines = next;
            }
        }
        if let Some(conditions) = self.conditions.get_mut(&path) {
            *conditions = std::mem::take(conditions)
                .into_iter()
                .map(|(line, condition)| (shift.apply(line), condition))
                .collect();
        }
        if moved {
            self.apply_diagnostics(ix, cx);
            self.send_breakpoints(&path);
            self.persist(cx);
        }
    }
}
