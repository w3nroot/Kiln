// Sous Windows, une application fenêtrée : pas de console derrière Kiln.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod appearance;
mod commit;
mod conflicts;
mod database_view;
mod demo;
mod diagram;
mod docker_view;
mod frame;
mod github_view;
mod grammars;
mod kube_view;
mod lsp;
mod palette;
mod quality_view;
mod replace_view;
mod repositories_view;
mod runner;
mod security_view;
mod services_model;
mod services_view;
mod terminal;
mod tests_view;
mod tray;
mod tree;
mod widgets;
mod workspace;

use std::path::PathBuf;

/// `rsdev [dossier]…` : une fenêtre par dossier.
fn main() {
    // SAFETY: rien n'a encore lancé de thread.
    unsafe { rsdev_core::environment::adopt_login_path() };
    let mut roots: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            appearance::init(true, cx);
            workspace::bind_keys(cx);
            terminal::bind_keys(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let store = rsdev_core::state::default_path();
            let script = std::env::var("RSDEV_DEMO").ok();
            // Sans dossier demandé, les projets de la dernière fois reviennent en onglets.
            let restored = match &store {
                Some(path) if roots.is_empty() => rsdev_core::state::State::load(path),
                _ => Default::default(),
            };
            if roots.is_empty() {
                let still_there = restored.open.into_iter().filter(|p| p.is_dir());
                let tabs: Vec<PathBuf> = still_there.collect();
                frame::open_tabs(tabs, restored.open_active, store, script, cx);
            } else {
                let mut roots = roots.drain(..);
                frame::open_window(roots.next(), store.clone(), script, cx);
                for root in roots {
                    frame::open_window(Some(root), store.clone(), None, cx);
                }
            }
            cx.activate(true);
        });
}
