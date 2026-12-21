//! Branche un serveur de langage sur les points d'accroche de l'éditeur.

use std::{
    ops::Range,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui_kit::component::{
    Rope, RopeExt as _,
    input::{
        CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider,
        InlayHintProvider,
    },
};
use gpui_kit::*;
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionContext, CompletionResponse, GotoDefinitionResponse,
    Hover, InlayHint, LocationLink,
};
use rsdev_core::lsp::Client;

use crate::workspace::Workspace;
use serde_json::{Value, json};

/// Réglage commun à toute l'application, lu par les éditeurs pendant qu'ils se redessinent.
pub static HINTS: AtomicBool = AtomicBool::new(true);

pub struct Provider {
    workspace: WeakEntity<Workspace>,
    client: Arc<Client>,
    uri: String,
}

impl Provider {
    /// Donne à l'éditeur la complétion, le survol et « aller à la définition ».
    pub fn attach(
        workspace: WeakEntity<Workspace>,
        client: Arc<Client>,
        uri: String,
        editor: &mut EditorState,
    ) {
        let provider = Rc::new(Self {
            workspace,
            client,
            uri,
        });
        let lsp = editor.lsp_mut();
        lsp.completion_provider = Some(provider.clone());
        lsp.hover_provider = Some(provider.clone());
        lsp.inlay_hint_provider = Some(provider.clone());
        lsp.definition_provider = Some(provider.clone());
        lsp.code_action_providers = vec![provider];
    }

    fn request<T: 'static + Send>(
        &self,
        method: &str,
        text: &Rope,
        offset: usize,
        cx: &mut App,
        read: impl FnOnce(Value) -> anyhow::Result<T> + Send + 'static,
    ) -> Task<anyhow::Result<T>> {
        let position = text.offset_to_position(offset);
        let response = self.client.request(
            method,
            json!({"textDocument": {"uri": self.uri}, "position": position}),
        );
        cx.background_spawn(async move {
            let value = response.await?.map_err(anyhow::Error::msg)?;
            read(value)
        })
    }
}

impl CompletionProvider for Provider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        // La saisie qui déclenche la complétion peut arriver avant que le document ait été
        // envoyé au serveur : on lui donne d'abord le texte courant, dans l'ordre des messages.
        self.client.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": self.uri, "version": rsdev_core::lsp::next_version()},
                "contentChanges": [{"text": text.to_string()}],
            }),
        );
        self.request("textDocument/completion", text, offset, cx, |value| {
            let response: Option<CompletionResponse> = serde_json::from_value(value)?;
            let mut items = match response {
                Some(CompletionResponse::Array(items)) => items,
                Some(CompletionResponse::List(list)) => list.items,
                None => Vec::new(),
            };
            items.sort_by(|a, b| a.sort_text.cmp(&b.sort_text));
            items.truncate(200);
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'))
    }
}

impl HoverProvider for Provider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Option<Hover>>> {
        self.request("textDocument/hover", text, offset, cx, |value| {
            Ok(serde_json::from_value(value)?)
        })
    }
}

impl InlayHintProvider for Provider {
    fn inlay_hints(
        &self,
        text: &Rope,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<InlayHint>>> {
        if !HINTS.load(Ordering::Relaxed) {
            return Task::ready(Ok(Vec::new()));
        }
        let range = lsp_types::Range::new(
            text.offset_to_position(range.start),
            text.offset_to_position(range.end),
        );
        let response = self.client.request(
            "textDocument/inlayHint",
            json!({"textDocument": {"uri": self.uri}, "range": range}),
        );
        cx.background_spawn(async move {
            let value = response.await?.map_err(anyhow::Error::msg)?;
            let hints: Option<Vec<InlayHint>> = serde_json::from_value(value)?;
            Ok(hints.unwrap_or_default())
        })
    }
}

impl DefinitionProvider for Provider {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<LocationLink>>> {
        self.request("textDocument/definition", text, offset, cx, |value| {
            let response: Option<GotoDefinitionResponse> = serde_json::from_value(value)?;
            let link = |location: lsp_types::Location| LocationLink {
                origin_selection_range: None,
                target_uri: location.uri,
                target_range: location.range,
                target_selection_range: location.range,
            };
            Ok(match response {
                Some(GotoDefinitionResponse::Scalar(location)) => vec![link(location)],
                Some(GotoDefinitionResponse::Array(list)) => list.into_iter().map(link).collect(),
                Some(GotoDefinitionResponse::Link(links)) => links,
                None => Vec::new(),
            })
        })
    }
}

impl CodeActionProvider for Provider {
    fn id(&self) -> SharedString {
        "lsp".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<CodeAction>>> {
        let text = state.read(cx).text().clone();
        let range = lsp_types::Range::new(
            text.offset_to_position(range.start),
            text.offset_to_position(range.end),
        );
        // Certaines corrections ne sont proposées qu'avec le diagnostic qu'elles corrigent.
        let diagnostics = self
            .workspace
            .upgrade()
            .map(|w| w.read(cx).diagnostics_on(&self.uri, range))
            .unwrap_or_default();
        let response = self.client.request(
            "textDocument/codeAction",
            json!({"textDocument": {"uri": self.uri}, "range": range,
                "context": {"diagnostics": diagnostics}}),
        );
        cx.background_spawn(async move {
            let value = response.await?.map_err(anyhow::Error::msg)?;
            let actions: Option<Vec<CodeActionOrCommand>> = serde_json::from_value(value)?;
            Ok(actions
                .unwrap_or_default()
                .into_iter()
                .filter_map(|a| match a {
                    CodeActionOrCommand::CodeAction(action) => Some(action),
                    CodeActionOrCommand::Command(_) => None,
                })
                .collect())
        })
    }

    fn perform_code_action(
        &self,
        _: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        let workspace = self.workspace.clone();
        let client = self.client.clone();
        window.spawn(cx, async move |cx| {
            let mut edit = action.edit.clone();
            if edit.is_none() {
                let response = client.request("codeAction/resolve", serde_json::to_value(&action)?);
                let value = response.await?.map_err(anyhow::Error::msg)?;
                edit = serde_json::from_value::<CodeAction>(value)?.edit;
            }
            if let Some(edit) = edit {
                cx.update(|window, cx| {
                    workspace.update(cx, |this, cx| this.apply_edit(edit, window, cx))
                })??;
            }
            Ok(())
        })
    }
}
