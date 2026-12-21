//! Les petits composants que plusieurs vues partagent, pour que l'interface reste cohérente.

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Un onglet de section (Failles, Changements…) : texte seul, souligné en orange quand il est choisi.
pub fn section_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(32.))
        .px_3()
        .cursor_pointer()
        .text_sm()
        .border_b_2()
        .border_color(if selected {
            cx.theme().primary
        } else {
            gpui::transparent_black()
        })
        .text_color(if selected {
            cx.theme().foreground
        } else {
            cx.theme().muted_foreground
        })
        .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
        .when(!selected, |d| {
            d.hover(|d| d.text_color(cx.theme().foreground))
        })
        .child(label.into())
}

/// L'état vide d'une liste : une icône, ce qui se passe et, dessous, ce qu'on peut faire.
pub fn empty_state(
    glyph: &'static str,
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    cx: &App,
) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .p_4()
        .child(
            div()
                .size(px(40.))
                .rounded(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().list_active)
                .child(crate::appearance::icon(glyph).text_color(cx.theme().primary)),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(520.))
                .text_xs()
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .child(hint.into()),
        )
}
