//! Les terminaux du projet : un shell par onglet.

use super::*;

impl Workspace {
    fn spawn_terminal(&mut self, cx: &mut Context<Self>) -> Option<Entity<TerminalView>> {
        let root = self.root.clone()?;
        match TerminalView::spawn(&root) {
            Ok(spawned) => Some(cx.new(|cx| TerminalView::new(spawned, cx))),
            Err(error) => {
                self.report(format!("Terminal impossible : {error}"), cx);
                None
            }
        }
    }

    /// Le terminal affiché, lancé à la première demande et relancé si son shell s'est terminé.
    pub(crate) fn open_terminal(&mut self, cx: &mut Context<Self>) -> Option<Entity<TerminalView>> {
        match self.terminals.get(self.active_terminal) {
            Some(terminal) if !terminal.read(cx).exited() => return Some(terminal.clone()),
            Some(_) => {
                let fresh = self.spawn_terminal(cx)?;
                self.terminals[self.active_terminal] = fresh;
            }
            None => {
                let fresh = self.spawn_terminal(cx)?;
                self.terminals.push(fresh);
                self.active_terminal = self.terminals.len() - 1;
            }
        }
        self.terminals.get(self.active_terminal).cloned()
    }

    pub(super) fn add_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = self.spawn_terminal(cx) {
            self.terminals.push(terminal);
            self.select_terminal(self.terminals.len() - 1, window, cx);
        }
    }

    pub(super) fn select_terminal(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(terminal) = self.terminals.get(ix).cloned() {
            self.active_terminal = ix;
            terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
            cx.notify();
        }
    }

    /// Fermer le dernier terminal masque la fenêtre.
    pub(super) fn close_terminal(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ix >= self.terminals.len() {
            return;
        }
        drop(self.terminals.remove(ix));
        if self.terminals.is_empty() {
            self.active_terminal = 0;
            self.panel = None;
            return self.focus_project(window, cx);
        }
        let active = self.active_terminal - usize::from(ix < self.active_terminal);
        self.select_terminal(active.min(self.terminals.len() - 1), window, cx);
    }

    pub(super) fn render_terminals(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.terminals.get(self.active_terminal)?.clone();
        let tabs =
            h_flex()
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .gap_1()
                .children((0..self.terminals.len()).map(|ix| {
                    h_flex()
                        .id(("terminal", ix))
                        .pl_2()
                        .gap_1()
                        .rounded_md()
                        .text_xs()
                        .when(ix == self.active_terminal, |d| d.bg(cx.theme().accent))
                        .hover(|d| d.bg(cx.theme().accent))
                        .child(format!("Shell {}", ix + 1))
                        .child(
                            Button::new(("close-terminal", ix))
                                .icon(IconName::Close)
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_terminal(ix, window, cx);
                                })),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_terminal(ix, window, cx)
                        }))
                }))
                .child(
                    Button::new("add-terminal")
                        .icon(IconName::Plus)
                        .ghost()
                        .xsmall()
                        .tooltip("Nouveau terminal")
                        .on_click(cx.listener(|this, _, window, cx| this.add_terminal(window, cx))),
                );
        Some(
            v_flex()
                .size_full()
                .child(tabs)
                .child(div().flex_1().min_h_0().child(shown))
                .into_any_element(),
        )
    }
}
