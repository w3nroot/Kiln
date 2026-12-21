//! Les colorations que la bibliothèque n'a pas : un composant Vue est du HTML dont les blocs `<script>` et `<style>`
//! sont dans un autre langage.

use gpui_kit::component::highlighter::LanguageRegistry;

const VUE_INJECTIONS: &str = r##"
((script_element
  (start_tag (attribute (attribute_name) @_name (quoted_attribute_value (attribute_value) @_value)))
  (raw_text) @injection.content)
 (#eq? @_name "lang")
 (#any-of? @_value "ts" "tsx")
 (#set! injection.language "typescript"))

((script_element
  (start_tag) @_tag
  (raw_text) @injection.content)
 (#not-match? @_tag "lang=[\"']tsx?[\"']")
 (#set! injection.language "javascript"))

((style_element
  (raw_text) @injection.content)
 (#set! injection.language "css"))
"##;

/// À appeler avant d'ouvrir un fichier ; sans effet la fois suivante.
pub fn register() {
    let registry = LanguageRegistry::singleton();
    if let Some(mut vue) = registry.language("html")
        && vue.injections != VUE_INJECTIONS
    {
        vue.name = "vue".into();
        vue.injections = VUE_INJECTIONS.into();
        vue.injection_languages = ["javascript", "typescript", "css"].map(Into::into).to_vec();
        registry.register("vue", &vue);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::Rope;
    use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};

    /// Le mot-clé `needle` est coloré autrement que le texte nu qui l'entoure.
    fn coloured(language: &str, source: &str, needle: &str) -> bool {
        let mut highlighter = SyntaxHighlighter::new(language);
        highlighter.update(None, &Rope::from(source), None);
        let theme = HighlightTheme::default_dark();
        let at = source.find(needle).unwrap();
        highlighter
            .styles(&(0..source.len()), theme.as_ref())
            .iter()
            .any(|(range, style)| range.contains(&at) && style.color.is_some())
    }

    #[test]
    fn vue_and_svelte_scripts_are_highlighted_in_their_own_language() {
        super::register();
        let vue = "<template><p>a</p></template>\n<script setup lang=\"ts\">\ninterface Item { id: number }\n</script>\n";
        assert!(coloured("vue", vue, "interface"), "TypeScript dans Vue");
        let js = "<script>\nconst answer = 42;\n</script>\n";
        assert!(coloured("vue", js, "const"), "JavaScript dans Vue");
        let svelte =
            "<script lang=\"ts\">\n  let count: number = 0;\n</script>\n<button>{count}</button>\n";
        assert!(coloured("svelte", svelte, "let"), "Svelte");
    }
}
