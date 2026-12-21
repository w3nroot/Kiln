//! Ce qui s'ouvre sans être du texte : les bases de données et les images.

use rsdev_core::database::{self, Source};

use super::*;
use crate::database_view::{DatabaseEvent, DatabaseView};

pub(super) enum Viewer {
    /// L'abonnement vit aussi longtemps que la vue.
    Database(Entity<DatabaseView>, #[allow(dead_code)] Subscription),
    Image(PathBuf),
    Settings,
}

impl Workspace {
    /// Ouvre `path` dans sa visionneuse, s'il en a une.
    pub(super) fn open_viewer(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let image = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&e.to_ascii_lowercase().as_str())
        });
        if database::is_database(path) {
            self.open_database(Source::Sqlite(path.to_path_buf()), window, cx);
        } else if image {
            self.viewer = Some(Viewer::Image(path.to_path_buf()));
        } else {
            return false;
        }
        self.status = path.display().to_string().into();
        cx.notify();
        true
    }

    fn open_database(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| DatabaseView::new(source, window, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                DatabaseEvent::Close => this.close_viewer(window, cx),
            });
        self.viewer = Some(Viewer::Database(view, subscription));
        cx.notify();
    }

    /// Les adresses des fichiers `.env` du projet, ou celle qu'on saisit.
    pub(super) fn choose_postgres(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let found = self
            .root
            .as_deref()
            .map(database::found_in)
            .unwrap_or_default();
        self.show_palette(Palette::connections, found, window, cx);
    }

    pub(super) fn connect_postgres(
        &mut self,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status = source.name().into();
        self.open_database(source, window, cx);
    }

    pub(super) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn render_viewer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(match self.viewer.as_ref()? {
            Viewer::Settings => self.render_settings(cx),
            Viewer::Database(view, _) => view.clone().into_any_element(),
            Viewer::Image(path) => {
                v_flex()
                    .size_full()
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .justify_between()
                            .px_3()
                            .py_1()
                            .text_sm()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                path.file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default(),
                            )
                            .child(
                                Button::new("close-image")
                                    .label("Fermer")
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_viewer(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        div().flex_1().min_h_0().p_4().child(
                            // Réduite si elle dépasse, jamais agrandie.
                            img(path.clone())
                                .size_full()
                                .object_fit(ObjectFit::ScaleDown)
                                .with_fallback(|| {
                                    div().child("Image illisible").into_any_element()
                                }),
                        ),
                    )
                    .into_any_element()
            }
        })
    }
}
