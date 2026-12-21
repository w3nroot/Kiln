// Pas de `super::*` : il ramènerait la macro `test` de GPUI, que `#[test]` appellerait en boucle.
use super::{Mode, Save, Workspace};
use gpui_kit::{
    Context, Entity, EntityInputHandler as _, Modifiers, TestAppContext, VisualTestContext, Window,
    point, px,
};
use std::fs;
use std::path::{Path, PathBuf};

fn open<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let root = root.to_path_buf();
    cx.add_window_view(|window, cx| Workspace::new(Some(root), window, cx))
}

fn type_text(this: &mut Workspace, text: &str, window: &mut Window, cx: &mut Context<Workspace>) {
    let editor = this.active_editor().unwrap();
    editor.update(cx, |editor, cx| {
        editor.replace_text_in_range(None, text, window, cx)
    });
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = rsdev_core::platform::canonical(dir.path()).unwrap();
    fs::write(root.join("a.txt"), "un").unwrap();
    fs::write(root.join("b.txt"), "deux").unwrap();
    (dir, root)
}

#[gpui_kit::test]
fn closing_a_modified_tab_asks_first(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(root.join("a.txt"), window, cx);
        type_text(this, "x", window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |this, window, cx| {
        assert!(this.tabs[0].modified);
        this.close(0, window, cx);
        assert_eq!(this.tabs.len(), 1, "la première demande ne ferme pas");
        this.close(0, window, cx);
        assert!(this.tabs.is_empty());
    });
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "un");
}

#[gpui_kit::test]
fn clicking_a_file_in_the_tree_opens_it_even_twice(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    cx.run_until_parked();
    // Les deux premières lignes de l'arbre, sous la barre de titre : a.txt puis b.txt.
    let (a, b) = (point(px(120.), px(80.)), point(px(120.), px(108.)));
    let active = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        workspace.read_with(cx, |this, _| {
            this.tabs.get(this.active).map(|t| t.document.name())
        })
    };
    cx.simulate_click(a, Modifiers::none());
    assert_eq!(active(cx).as_deref(), Some("a.txt"));
    cx.simulate_click(b, Modifiers::none());
    assert_eq!(active(cx).as_deref(), Some("b.txt"));
    // Revenir par l'onglet, puis recliquer le fichier encore sélectionné dans l'arbre.
    workspace.update_in(cx, |this, window, cx| this.activate(0, window, cx));
    cx.simulate_click(b, Modifiers::none());
    assert_eq!(active(cx).as_deref(), Some("b.txt"));
}

#[gpui_kit::test]
fn quitting_with_unsaved_work_asks_first(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(root.join("a.txt"), window, cx);
        type_text(this, "x", window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |this, _, cx| {
        assert!(!this.confirm_quit(cx));
        assert!(this.confirm_quit(cx));
    });
}

#[gpui_kit::test]
fn a_folder_cannot_replace_unsaved_work(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (_other, other) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(root.join("a.txt"), window, cx);
        type_text(this, "x", window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |this, window, cx| {
        this.set_root(other.clone(), cx);
        assert_eq!(this.root(), Some(root.as_path()));
        this.save(&Save, window, cx);
        this.set_root(other.clone(), cx);
        assert_eq!(this.root(), Some(other.as_path()));
        assert!(this.tabs.is_empty());
    });
}

#[gpui_kit::test]
fn external_changes_reload_only_unmodified_tabs(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(root.join("a.txt"), window, cx);
        type_text(this, "moi ", window, cx);
        this.open_file(root.join("b.txt"), window, cx);
    });
    cx.run_until_parked();
    fs::write(root.join("a.txt"), "ailleurs").unwrap();
    fs::write(root.join("b.txt"), "ailleurs").unwrap();
    workspace.update_in(cx, |this, window, cx| {
        this.refresh_from_disk(window, cx);
        let texts: Vec<_> = this
            .tabs
            .iter()
            .map(|t| t.editor.read(cx).value())
            .collect();
        assert_eq!(texts, ["moi un", "ailleurs"]);
    });
}

#[gpui_kit::test]
fn going_back_and_forward_follows_the_jumps(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_at(root.join("a.txt"), None, window, cx);
        this.open_at(root.join("b.txt"), Some((0, 2)), window, cx);
        let active = |this: &Workspace| this.tabs[this.active].document.name();
        this.go(true, window, cx);
        assert_eq!(active(this), "a.txt");
        this.go(true, window, cx);
        assert_eq!(active(this), "a.txt", "rien avant le premier fichier");
        this.go(false, window, cx);
        assert_eq!(active(this), "b.txt");
        let at = this.tabs[this.active].editor.read(cx).cursor_position();
        assert_eq!(at.character, 2);
    });
}

#[gpui_kit::test]
fn a_file_can_be_created_then_renamed_in_its_tab(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.use_path(Mode::NewFile, "d/c.txt", window, cx);
        this.use_path(Mode::MoveFile, "e.txt", window, cx);
        assert_eq!(this.tabs.len(), 1);
        assert_eq!(this.tabs[0].document.path(), root.join("e.txt"));
    });
    assert!(!root.join("d/c.txt").exists());
}

#[gpui_kit::test]
fn renaming_a_folder_from_the_tree_keeps_its_files_open(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/a.txt"), "un").unwrap();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(root.join("src/a.txt"), window, cx);
        this.move_path(root.join("src"), "lib", window, cx);
        assert_eq!(this.tabs.len(), 1);
        assert_eq!(this.tabs[0].document.path(), root.join("lib/a.txt"));
    });
}

#[gpui_kit::test]
fn replacing_spares_unsaved_files(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(a.clone(), window, cx);
        type_text(this, "x", window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |this, window, cx| {
        this.replace_in(&[a.clone(), b.clone()], window, cx);
        assert!(this.status.contains("Enregistrez"));
    });
    assert_eq!(fs::read_to_string(&b).unwrap(), "deux");
}

#[gpui_kit::test]
fn split_panes_stay_in_place_when_focus_moves(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(a.clone(), window, cx);
        this.open_file(b.clone(), window, cx);
        this.toggle_split(window, cx);
    });
    cx.run_until_parked();
    // Cliquer le volet de gauche le rend actif ; b.txt reste à droite.
    workspace.update_in(cx, |this, window, cx| {
        assert_eq!(this.tabs[this.active].document.path(), b);
        let left = this.tabs[0].editor.clone();
        this.focus_pane(&left, window, cx);
        assert_eq!(this.tabs[this.active].document.path(), a);
        assert!(this.split.is_some());
        this.close(1, window, cx);
        assert!(this.split.is_none(), "le volet de b.txt n'existe plus");
    });
}

#[gpui_kit::test]
fn a_refactoring_can_create_a_file_and_fill_it(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    let new = root.join("sous/neuf.txt");
    let uri = |path: &Path| rsdev_core::lsp::uri::from_path(path);
    let edit = serde_json::from_value(serde_json::json!({"documentChanges": [
        {"kind": "create", "uri": uri(&new)},
        {"textDocument": {"uri": uri(&new), "version": null},
         "edits": [{"range": {"start": {"line": 0, "character": 0},
                              "end": {"line": 0, "character": 0}}, "newText": "contenu"}]},
        {"kind": "rename", "oldUri": uri(&root.join("b.txt")), "newUri": uri(&root.join("c.txt"))}
    ]}))
    .unwrap();
    workspace.update_in(cx, |this, window, cx| {
        this.apply_edit(edit, window, cx);
        assert_eq!(this.active_editor().unwrap().read(cx).value(), "contenu");
        assert!(
            this.tabs[this.active].modified,
            "rien n'est enregistré d'office"
        );
    });
    assert!(new.is_file() && root.join("c.txt").is_file() && !root.join("b.txt").exists());
}

#[gpui_kit::test]
fn autosave_is_opt_in(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(root.join("a.txt"), window, cx);
        type_text(this, "x", window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |this, _, cx| {
        this.autosave(cx);
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "un");
        this.toggle_autosave(cx);
        this.autosave(cx);
        assert!(!this.tabs[0].modified);
    });
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "xun");
}

#[gpui_kit::test]
fn closing_the_others_keeps_unsaved_files_and_reopens_the_last_one(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(root.join("a.txt"), window, cx);
        type_text(this, "x", window, cx);
        this.open_file(root.join("b.txt"), window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |this, window, cx| {
        this.close_others(false, window, cx);
        assert_eq!(this.tabs.len(), 1, "a.txt n'est pas enregistré");
        this.reopen_tab(window, cx);
        assert_eq!(this.tabs.len(), 2);
    });
}

#[gpui_kit::test]
fn breakpoints_follow_inserted_lines_and_come_back_when_discarded(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open(cx, &root);
    let path = root.join("a.txt");
    workspace.update_in(cx, |this, window, cx| {
        this.open_file(path.clone(), window, cx);
        this.toggle_bookmark(cx);
        type_text(this, "\n", window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |this, window, cx| {
        assert_eq!(this.bookmarks[&path].first(), Some(&1));
        this.close(0, window, cx);
        this.close(0, window, cx);
        assert_eq!(this.bookmarks[&path].first(), Some(&0));
    });
}
