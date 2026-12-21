//! Les extraits de code (snippets) : ceux qui sont livrés, ceux de l'utilisateur et ceux du projet, et leur expansion.
//!
//! Syntaxe d'un corps, comme dans VS Code : `$1`, `$2`… sont des arrêts de tabulation, `${1:défaut}` un arrêt avec un texte
//! proposé, `$0` la position finale, `\$` un dollar. Plusieurs arrêts de même numéro se remplissent ensemble.
//!
//! Les extraits de l'utilisateur sont dans `snippets.json` (à côté de l'état de Kiln), ceux du projet dans
//! `.kiln/snippets.json`, sous la forme `{"rust": [{"prefix": "tf", "description": "…", "body": "…"}], "all": […]}`. Un
//! extrait du projet l'emporte sur celui de l'utilisateur, qui l'emporte sur le livré, quand le préfixe est le même.

use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub prefix: String,
    pub description: String,
    pub body: String,
}

fn snippet(prefix: &str, description: &str, body: &str) -> Snippet {
    Snippet {
        prefix: prefix.into(),
        description: description.into(),
        body: body.into(),
    }
}

/// Les extraits livrés avec Kiln pour `language` (le nom donné par `language::language_for`).
pub fn builtin(language: &str) -> Vec<Snippet> {
    match language {
        "rust" => vec![
            snippet("fn", "Fonction", "fn ${1:nom}(${2}) {\n\t$0\n}"),
            snippet("test", "Test unitaire", "#[test]\nfn ${1:nom}() {\n\t$0\n}"),
            snippet(
                "mod tests",
                "Module de tests",
                "#[cfg(test)]\nmod tests {\n\tuse super::*;\n\n\t#[test]\n\tfn ${1:nom}() {\n\t\t$0\n\t}\n}",
            ),
            snippet("impl", "Bloc impl", "impl ${1:Type} {\n\t$0\n}"),
            snippet(
                "struct",
                "Structure",
                "#[derive(Debug, Clone)]\npub struct ${1:Nom} {\n\t$0\n}",
            ),
            snippet(
                "match",
                "Expression match",
                "match ${1:valeur} {\n\t${2:motif} => $0,\n\t_ => {}\n}",
            ),
            snippet(
                "if let",
                "if let",
                "if let Some(${1:x}) = ${2:valeur} {\n\t$0\n}",
            ),
            snippet(
                "for",
                "Boucle for",
                "for ${1:x} in ${2:iterateur} {\n\t$0\n}",
            ),
            snippet(
                "println",
                "Afficher une ligne",
                "println!(\"${1:{}}\", ${2:valeur});$0",
            ),
        ],
        "typescript" | "tsx" | "javascript" => vec![
            snippet("fn", "Fonction", "function ${1:nom}(${2}) {\n\t$0\n}"),
            snippet(
                "af",
                "Fonction fléchée",
                "const ${1:nom} = (${2}) => {\n\t$0\n}",
            ),
            snippet("if", "Condition", "if (${1:condition}) {\n\t$0\n}"),
            snippet(
                "for",
                "Boucle for",
                "for (const ${1:x} of ${2:liste}) {\n\t$0\n}",
            ),
            snippet(
                "try",
                "try / catch",
                "try {\n\t$1\n} catch (${2:erreur}) {\n\t$0\n}",
            ),
            snippet("imp", "Import", "import { ${2} } from '${1:module}'$0"),
            snippet("cl", "console.log", "console.log($1)$0"),
            snippet(
                "desc",
                "Suite de tests",
                "describe('${1:nom}', () => {\n\tit('${2:fait quelque chose}', () => {\n\t\t$0\n\t})\n})",
            ),
        ],
        "python" => vec![
            snippet("def", "Fonction", "def ${1:nom}(${2}):\n\t${0:pass}"),
            snippet(
                "class",
                "Classe",
                "class ${1:Nom}:\n\tdef __init__(self${2}):\n\t\t${0:pass}",
            ),
            snippet("if", "Condition", "if ${1:condition}:\n\t$0"),
            snippet("for", "Boucle for", "for ${1:x} in ${2:liste}:\n\t$0"),
            snippet(
                "try",
                "try / except",
                "try:\n\t$1\nexcept ${2:Exception} as ${3:e}:\n\t$0",
            ),
            snippet(
                "main",
                "Point d'entrée",
                "if __name__ == \"__main__\":\n\t$0",
            ),
            snippet("test", "Test pytest", "def test_${1:nom}():\n\t$0"),
        ],
        "go" => vec![
            snippet("func", "Fonction", "func ${1:nom}(${2}) ${3}{\n\t$0\n}"),
            snippet(
                "iferr",
                "Gestion d'erreur",
                "if err != nil {\n\treturn ${1:err}\n}\n$0",
            ),
            snippet(
                "for",
                "Boucle for",
                "for ${1:i} := 0; $1 < ${2:n}; $1++ {\n\t$0\n}",
            ),
            snippet("test", "Test", "func Test${1:Nom}(t *testing.T) {\n\t$0\n}"),
            snippet("struct", "Structure", "type ${1:Nom} struct {\n\t$0\n}"),
        ],
        "java" => vec![
            snippet(
                "main",
                "Méthode main",
                "public static void main(String[] args) {\n\t$0\n}",
            ),
            snippet("sout", "System.out.println", "System.out.println($1);$0"),
            snippet("test", "Test JUnit", "@Test\nvoid ${1:nom}() {\n\t$0\n}"),
            snippet(
                "for",
                "Boucle for",
                "for (${1:Type} ${2:x} : ${3:liste}) {\n\t$0\n}",
            ),
            snippet("class", "Classe", "public class ${1:Nom} {\n\t$0\n}"),
        ],
        "html" => vec![
            snippet(
                "html5",
                "Page HTML",
                "<!DOCTYPE html>\n<html lang=\"fr\">\n<head>\n\t<meta charset=\"utf-8\">\n\t<title>${1:Titre}</title>\n</head>\n<body>\n\t$0\n</body>\n</html>",
            ),
            snippet(
                "link",
                "Feuille de style",
                "<link rel=\"stylesheet\" href=\"${1:style.css}\">$0",
            ),
            snippet(
                "script",
                "Script",
                "<script src=\"${1:script.js}\"></script>$0",
            ),
        ],
        "bash" => vec![
            snippet(
                "#!",
                "Script sûr",
                "#!/usr/bin/env bash\nset -euo pipefail\n\n$0",
            ),
            snippet("if", "Condition", "if [ ${1:condition} ]; then\n\t$0\nfi"),
            snippet(
                "for",
                "Boucle for",
                "for ${1:x} in ${2:liste}; do\n\t$0\ndone",
            ),
        ],
        "markdown" => vec![
            snippet("link", "Lien", "[${1:texte}](${2:adresse})$0"),
            snippet("code", "Bloc de code", "```${1:langage}\n$0\n```"),
            snippet(
                "table",
                "Tableau",
                "| ${1:Titre} | ${2:Titre} |\n| --- | --- |\n| $0 |  |",
            ),
        ],
        _ => Vec::new(),
    }
}

/// Lit un fichier `snippets.json` : les extraits de `language` puis ceux de `all`.
pub fn from_file(path: &Path, language: &str) -> Vec<Snippet> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    [language, "all"]
        .iter()
        .filter_map(|key| json.get(*key)?.as_array())
        .flatten()
        .filter_map(|item| {
            let prefix = item.get("prefix")?.as_str()?.trim();
            let body = item.get("body")?.as_str()?;
            // Une liste de lignes est acceptée, comme dans VS Code.
            (!prefix.is_empty()).then(|| Snippet {
                prefix: prefix.into(),
                description: item
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or_default()
                    .into(),
                body: body.into(),
            })
        })
        .collect()
}

fn user_file() -> Option<PathBuf> {
    crate::state::default_path().map(|state| state.with_file_name("snippets.json"))
}

/// Les extraits utilisables pour `language` dans le projet `root` : livrés, de l'utilisateur, puis du projet ; le
/// dernier arrivé remplace le précédent de même préfixe. Classés par préfixe.
pub fn available(language: &str, root: Option<&Path>) -> Vec<Snippet> {
    available_with(language, root, &[])
}

/// Comme [`available`], avec en plus les fichiers d'extraits des greffons, placés entre les extraits livrés et ceux de
/// l'utilisateur.
pub fn available_with(language: &str, root: Option<&Path>, plugins: &[PathBuf]) -> Vec<Snippet> {
    let mut all = builtin(language);
    let plugin_layers = plugins.iter().map(|file| from_file(file, language));
    let user = user_file().map(|file| from_file(&file, language));
    let project = root.map(|root| from_file(&root.join(".kiln/snippets.json"), language));
    for layer in plugin_layers.chain(user).chain(project) {
        for snippet in layer {
            all.retain(|s| s.prefix != snippet.prefix);
            all.push(snippet);
        }
    }
    all.sort_by(|a, b| a.prefix.cmp(&b.prefix));
    all
}

/// Le texte à insérer et où se placer ensuite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    pub text: String,
    /// Les endroits où poser les curseurs : tous les arrêts du plus petit numéro (le texte proposé y est sélectionné),
    /// ou à défaut la position finale `$0`, ou la fin du texte.
    pub cursors: Vec<Range<usize>>,
    /// Tous les groupes d'arrêts dans l'ordre où Tab les visite : `$1`, `$2`…, puis `$0`. Le premier est `cursors`.
    pub groups: Vec<Vec<Range<usize>>>,
}

/// Le passage d'un arrêt à l'autre d'un extrait déjà inséré (Tab). Les positions sont celles du texte du fichier ; quand
/// l'utilisateur tape dans un arrêt, les suivants glissent d'autant, ce que `advance` recalcule d'après la longueur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    groups: Vec<Vec<Range<usize>>>,
    /// Le groupe où l'on se trouve.
    current: usize,
    /// La longueur du texte quand les curseurs ont été posés sur le groupe courant.
    length: usize,
}

impl Session {
    /// Une session après l'insertion de `expansion` à `start`, dans un texte qui fait maintenant `length` octets.
    /// `None` si l'extrait n'a qu'un seul groupe d'arrêts : il n'y a nulle part où aller.
    pub fn new(expansion: &Expansion, start: usize, length: usize) -> Option<Self> {
        (expansion.groups.len() > 1).then(|| Self {
            groups: expansion
                .groups
                .iter()
                .map(|g| g.iter().map(|r| start + r.start..start + r.end).collect())
                .collect(),
            current: 0,
            length,
        })
    }

    /// Passe au groupe suivant, `length` étant la longueur actuelle du texte. Rend les plages à sélectionner, et si c'était
    /// le dernier groupe (la session se termine). `None` quand la session était déjà finie.
    pub fn advance(&mut self, length: usize) -> Option<(Vec<Range<usize>>, bool)> {
        let here = self.groups.get(self.current)?;
        // Chaque curseur du groupe courant a remplacé son texte par le même texte tapé : la longueur a bougé d'autant
        // par curseur. Une position après le k-ième curseur glisse de k fois ce décalage.
        let per_cursor = (length as isize - self.length as isize) / here.len().max(1) as isize;
        let ends: Vec<usize> = here.iter().map(|r| r.end).collect();
        let shift = |p: usize| -> usize {
            let before = ends.iter().filter(|&&e| e <= p).count() as isize;
            (p as isize + per_cursor * before).max(0) as usize
        };
        // Le groupe courant est déjà à sa place d'après la saisie ; on recale ceux d'après.
        for group in &mut self.groups[self.current + 1..] {
            for r in group {
                *r = shift(r.start)..shift(r.end);
            }
        }
        self.current += 1;
        self.length = length;
        let next = self.groups.get(self.current)?.clone();
        Some((next, self.current + 1 >= self.groups.len()))
    }
}

/// Déplie `body` : retire la syntaxe des arrêts, indente les lignes suivantes avec `indent` et remplace les
/// tabulations par `tab` (l'indentation du fichier).
pub fn expand(body: &str, indent: &str, tab: &str) -> Expansion {
    let mut text = String::new();
    let mut stops: Vec<(u32, Range<usize>)> = Vec::new();
    let mut chars = body.chars().peekable();
    let push = |text: &mut String, c: char| match c {
        '\n' => {
            text.push('\n');
            text.push_str(indent);
        }
        '\t' => text.push_str(tab),
        c => text.push(c),
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'$') => {
                chars.next();
                text.push('$');
            }
            '$' => match chars.peek().copied() {
                Some(d) if d.is_ascii_digit() => {
                    chars.next();
                    stops.push((d.to_digit(10).unwrap_or(0), text.len()..text.len()));
                }
                Some('{') => {
                    chars.next();
                    let mut number = String::new();
                    while let Some(&d) = chars.peek() {
                        if !d.is_ascii_digit() {
                            break;
                        }
                        number.push(d);
                        chars.next();
                    }
                    let Ok(number) = number.parse::<u32>() else {
                        // `${` sans numéro : on garde le texte tel quel.
                        text.push_str("${");
                        continue;
                    };
                    let start = text.len();
                    if chars.peek() == Some(&':') {
                        chars.next();
                        // Le texte proposé va jusqu'à l'accolade fermante qui équilibre l'ouvrante.
                        let mut depth = 1;
                        for d in chars.by_ref() {
                            match d {
                                '{' => depth += 1,
                                '}' => {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                _ => {}
                            }
                            push(&mut text, d);
                        }
                    } else {
                        // `${1}` : pas de texte, on referme.
                        for d in chars.by_ref() {
                            if d == '}' {
                                break;
                            }
                        }
                    }
                    stops.push((number, start..text.len()));
                }
                _ => text.push('$'),
            },
            c => push(&mut text, c),
        }
    }
    // Le plus petit numéro non nul d'abord ; `$0` seulement s'il n'y en a pas.
    let mut numbers: Vec<u32> = stops.iter().map(|(n, _)| *n).filter(|&n| n > 0).collect();
    numbers.sort_unstable();
    numbers.dedup();
    if stops.iter().any(|(n, _)| *n == 0) {
        numbers.push(0);
    }
    let mut groups: Vec<Vec<Range<usize>>> = numbers
        .iter()
        .map(|number| {
            stops
                .iter()
                .filter(|(n, _)| n == number)
                .map(|(_, r)| r.clone())
                .collect()
        })
        .collect();
    let first = stops.iter().map(|(n, _)| *n).filter(|&n| n > 0).min();
    let wanted = first.unwrap_or(0);
    let mut cursors: Vec<Range<usize>> = stops
        .iter()
        .filter(|(n, _)| *n == wanted)
        .map(|(_, r)| r.clone())
        .collect();
    if cursors.is_empty() {
        cursors.push(text.len()..text.len());
    }
    if groups.is_empty() {
        groups.push(cursors.clone());
    }
    Expansion {
        text,
        cursors,
        groups,
    }
}

/// Le mot juste avant `offset` (lettres, chiffres, `_`, ainsi que `#`, `!` et espaces internes d'un préfixe comme
/// `mod tests`), pour retrouver un préfixe tapé : on essaie le plus long des préfixes connus qui termine là.
pub fn prefix_before<'a>(
    text: &str,
    offset: usize,
    snippets: &'a [Snippet],
) -> Option<(&'a Snippet, usize)> {
    let before = text.get(..offset)?;
    snippets
        .iter()
        .filter(|s| before.ends_with(s.prefix.as_str()))
        .filter(|s| {
            // Le préfixe commence un mot : pas de lettre juste avant (`transform` ne déclenche pas `for`).
            let start = offset - s.prefix.len();
            !text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
        .max_by_key(|s| s.prefix.len())
        .map(|s| (s, offset - s.prefix.len()))
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    #[test]
    fn tab_visits_every_stop_in_order_and_follows_what_was_typed() {
        let e = expand("for ${1:i} in ${2:0..n} {\n\t$0\n}", "", "  ");
        assert_eq!(e.groups.len(), 3, "$1, $2 puis $0");
        assert_eq!(e.groups[0], e.cursors);
        // Inséré en 10 dans un texte qui fait maintenant 10 + e.text.len() octets.
        let total = 10 + e.text.len();
        let mut session = Session::new(&e, 10, total).unwrap();
        // L'utilisateur remplace « i » (1 caractère) par « index » (5) : le texte grandit de 4.
        let (second, last) = session.advance(total + 4).unwrap();
        assert!(!last);
        assert_eq!(second[0].start, 10 + e.groups[1][0].start + 4);
        assert_eq!(second[0].len(), e.groups[1][0].len());
        // Sans toucher au deuxième arrêt, on passe au dernier, qui a glissé lui aussi de 4.
        let (third, last) = session.advance(total + 4).unwrap();
        assert!(last);
        assert_eq!(third[0].start, 10 + e.groups[2][0].start + 4);
        assert_eq!(session.advance(total + 4), None, "la session est finie");
    }

    #[test]
    fn a_snippet_with_one_stop_group_has_no_session() {
        let e = expand("println!(\"$1\");", "", "  ");
        assert!(Session::new(&e, 0, e.text.len()).is_none());
        let plain = expand("fn main() {}", "", "  ");
        assert_eq!(plain.groups.len(), 1);
    }

    #[test]
    fn several_cursors_in_a_stop_shift_the_next_ones_for_each_cursor_before_them() {
        // `$1` deux fois, puis `$2` : taper 3 caractères à chaque `$1` décale `$2` de 6.
        let e = expand("$1-$1-$2", "", "  ");
        let mut session = Session::new(&e, 0, e.text.len()).unwrap();
        let (next, _) = session.advance(e.text.len() + 6).unwrap();
        assert_eq!(next, [e.groups[1][0].start + 6..e.groups[1][0].end + 6]);
    }

    #[test]
    fn plugin_snippets_sit_between_the_built_in_and_the_users_own() {
        let dir = std::env::temp_dir().join(format!("kiln-snip-plugin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("snippets.json");
        std::fs::write(
            &file,
            r#"{"all": [{"prefix": "sig", "description": "signature", "body": "-- ${1:moi}"}],
                "rust": [{"prefix": "fn", "description": "mien", "body": "fn mien() {}"}]}"#,
        )
        .unwrap();
        let with = available_with("rust", None, std::slice::from_ref(&file));
        assert!(with.iter().any(|s| s.prefix == "sig"));
        // Un extrait de greffon remplace le livré de même préfixe.
        assert_eq!(
            with.iter().find(|s| s.prefix == "fn").unwrap().body,
            "fn mien() {}"
        );
        assert!(available("rust", None).iter().all(|s| s.prefix != "sig"));
    }

    use super::*;

    #[test]
    fn stops_defaults_and_final_position_are_resolved() {
        let e = expand("fn ${1:nom}(${2}) {\n\t$0\n}", "  ", "    ");
        assert_eq!(e.text, "fn nom() {\n      \n  }");
        // Le premier arrêt : le texte proposé `nom` est sélectionné.
        assert_eq!(e.cursors, [3..6]);
        assert_eq!(&e.text[e.cursors[0].clone()], "nom");
    }

    #[test]
    fn same_numbered_stops_are_filled_together() {
        let e = expand("for ${1:i} := 0; $1 < ${2:n}; $1++ {\n\t$0\n}", "", "\t");
        assert_eq!(e.cursors.len(), 3);
        assert_eq!(&e.text[e.cursors[0].clone()], "i");
        assert!(e.cursors[1].is_empty() && e.cursors[2].is_empty());
    }

    #[test]
    fn the_final_stop_is_used_when_there_is_no_other() {
        let e = expand("Hello $0 !", "", "\t");
        assert_eq!(e.text, "Hello  !");
        assert_eq!(e.cursors, [6..6]);
        // Sans aucun arrêt, le curseur finit à la fin.
        let plain = expand("abc", "", "\t");
        assert_eq!(plain.cursors, [3..3]);
    }

    #[test]
    fn escaped_dollars_and_nested_braces_are_kept() {
        let e = expand("prix \\$5 et ${1:{a: {b}}}", "", "\t");
        assert_eq!(e.text, "prix $5 et {a: {b}}");
        assert_eq!(&e.text[e.cursors[0].clone()], "{a: {b}}");
        // Un dollar isolé reste un dollar.
        assert_eq!(expand("a $ b", "", "\t").text, "a $ b");
    }

    #[test]
    fn a_typed_prefix_is_found_before_the_cursor() {
        let all = builtin("rust");
        let text = "    mod tests";
        let (found, start) = prefix_before(text, text.len(), &all).unwrap();
        assert_eq!(found.prefix, "mod tests");
        assert_eq!(start, 4);
        // `for` collé à une lettre ne déclenche rien.
        let go = builtin("go");
        assert!(prefix_before("transfor", 8, &go).is_none());
        let text = "x\nfor";
        assert_eq!(prefix_before(text, text.len(), &go).unwrap().1, 2);
    }

    #[test]
    fn project_snippets_replace_built_in_ones() {
        let dir = std::env::temp_dir().join(format!("kiln-snip-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".kiln")).unwrap();
        std::fs::write(
            dir.join(".kiln/snippets.json"),
            r#"{"rust":[{"prefix":"fn","description":"Mienne","body":"fn mien() {}"},{"prefix":"zz","body":"zz"}],"all":[{"prefix":"tout","body":"t"}],"go":[{"prefix":"go-seul","body":"g"}]}"#,
        )
        .unwrap();
        let all = available("rust", Some(&dir));
        let fn_snippet = all.iter().find(|s| s.prefix == "fn").unwrap();
        assert_eq!(fn_snippet.body, "fn mien() {}");
        assert_eq!(all.iter().filter(|s| s.prefix == "fn").count(), 1);
        assert!(all.iter().any(|s| s.prefix == "zz"));
        assert!(all.iter().any(|s| s.prefix == "tout"));
        // Ceux d'un autre langage n'y sont pas.
        assert!(!all.iter().any(|s| s.prefix == "go-seul"));
        // Classés par préfixe.
        assert!(all.windows(2).all(|w| w[0].prefix <= w[1].prefix));
        // Un fichier absent ou invalide ne gêne pas.
        assert!(from_file(&dir.join("nope.json"), "rust").is_empty());
    }
}
