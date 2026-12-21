//! La signature de la fonction qu'on est en train d'appeler.

use lsp_types::{ParameterLabel, SignatureHelp};

/// La signature et, en octets, le paramètre en cours de saisie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    pub active: Option<(usize, usize)>,
}

pub fn read(help: SignatureHelp) -> Option<Signature> {
    let ix = help.active_signature.unwrap_or(0) as usize;
    let mut signatures = help.signatures;
    if ix >= signatures.len() {
        return None;
    }
    let signature = signatures.swap_remove(ix);
    let active = signature.active_parameter.or(help.active_parameter);
    let parameters = signature.parameters.unwrap_or_default();
    // Les paramètres sont nommés dans l'ordre : chercher après le précédent évite les homonymes.
    let mut from = signature.label.find('(').unwrap_or(0);
    let mut found = None;
    for (n, parameter) in parameters.iter().enumerate() {
        let ParameterLabel::Simple(name) = &parameter.label else {
            break;
        };
        let Some(at) = signature.label[from..].find(name.as_str()) else {
            break;
        };
        let range = (from + at, from + at + name.len());
        from = range.1;
        if Some(n as u32) == active {
            found = Some(range);
            break;
        }
    }
    Some(Signature {
        label: signature.label,
        active: found,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_the_current_parameter_even_when_names_repeat() {
        let help = serde_json::from_value(serde_json::json!({
            "activeParameter": 1,
            "signatures": [{"label": "fn a(x: u8, x: u8)",
                "parameters": [{"label": "x: u8"}, {"label": "x: u8"}]}]
        }))
        .unwrap();
        assert_eq!(read(help).unwrap().active, Some((12, 17)));
    }
}
