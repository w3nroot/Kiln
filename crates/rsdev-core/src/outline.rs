//! Où l'on est dans un fichier : les symboles qui entourent le curseur.

use lsp_types::{DocumentSymbol, Position};

/// Les noms des symboles qui contiennent la position, du plus large au plus précis.
pub fn enclosing(symbols: &[DocumentSymbol], at: Position) -> Vec<String> {
    let mut names = Vec::new();
    let mut level = symbols;
    while let Some(symbol) = level
        .iter()
        .find(|s| s.range.start <= at && at <= s.range.end)
    {
        names.push(symbol.name.clone());
        level = symbol.children.as_deref().unwrap_or_default();
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_symbols_are_listed_from_the_outside() {
        let symbols: Vec<DocumentSymbol> = serde_json::from_value(serde_json::json!([{
            "name": "impl Panier", "kind": 19,
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 9, "character": 1}},
            "selectionRange": {"start": {"line": 0, "character": 5}, "end": {"line": 0, "character": 11}},
            "children": [{"name": "total", "kind": 6,
                "range": {"start": {"line": 1, "character": 4}, "end": {"line": 3, "character": 5}},
                "selectionRange": {"start": {"line": 1, "character": 7}, "end": {"line": 1, "character": 12}}}]
        }]))
        .unwrap();
        assert_eq!(
            enclosing(&symbols, Position::new(2, 8)),
            ["impl Panier", "total"]
        );
        assert_eq!(enclosing(&symbols, Position::new(5, 0)), ["impl Panier"]);
        assert!(enclosing(&symbols, Position::new(12, 0)).is_empty());
    }
}
