//! Les paramètres attendus, affichés sous l'éditeur pendant qu'on écrit un appel.

use lsp_types::SignatureHelp;
use rsdev_core::lsp::signature;

use super::*;

impl Workspace {
    /// Après une saisie : le serveur répond vide dès qu'on est sorti de l'appel.
    pub(super) fn follow_signature(
        &mut self,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let editor = editor.read(cx);
        let text = editor.text().to_string();
        let opens = text[..editor.cursor()].ends_with(['(', ',']);
        if opens || self.signature.is_some() {
            self.ask_signature(cx);
        }
    }

    pub(super) fn ask_signature(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = tab.document.path().to_path_buf();
        let position = tab.editor.read(cx).cursor_position();
        let Some(server) = self.server_for(&path).filter(|s| s.ready) else {
            return;
        };
        let response = server.client.request(
            "textDocument/signatureHelp",
            json!({"textDocument": {"uri": uri::from_path(&path)}, "position": position}),
        );
        // Libérer la tâche précédente écarte sa réponse, qui arriverait en retard.
        self.asking_signature = Some(cx.spawn(async move |this, cx| {
            let help = match response.await {
                Ok(Ok(value)) => serde_json::from_value::<Option<SignatureHelp>>(value)
                    .ok()
                    .flatten(),
                _ => None,
            };
            this.update(cx, |this, cx| {
                this.signature = help.and_then(signature::read);
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn forget_signature(&mut self) {
        self.signature = None;
        self.asking_signature = None;
    }

    pub(super) fn render_signature(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let signature = self.signature.as_ref()?;
        let (before, active, after) = match signature.active {
            Some((start, end)) => (
                &signature.label[..start],
                &signature.label[start..end],
                &signature.label[end..],
            ),
            None => (signature.label.as_str(), "", ""),
        };
        let part = |text: &str| div().flex_shrink_0().child(text.to_owned());
        Some(
            h_flex()
                .flex_shrink_0()
                .overflow_hidden()
                .px_3()
                .py_1()
                .border_t_1()
                .border_color(cx.theme().border)
                .font_family(cx.theme().mono_font_family.clone())
                .text_sm()
                .whitespace_nowrap()
                .child(part(before))
                .child(
                    part(active)
                        .text_color(cx.theme().primary)
                        .font_weight(FontWeight::BOLD),
                )
                .child(part(after)),
        )
    }
}
