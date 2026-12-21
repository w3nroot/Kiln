//! L'audit du code source : des secrets oubliés (clés, jetons, mots de passe, adresses avec identifiants) et des
//! constructions dangereuses, par langage. C'est une lecture ligne à ligne par motifs, pas une analyse de flux :
//! elle signale ce qui mérite un coup d'œil, avec la raison et le correctif, et peut se tromper dans les deux sens.
//!
//! Une ligne qui contient `nosec` ou `kiln-ignore` est ignorée (à écrire en commentaire, avec la justification).

use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;

use super::{Category, Finding, Severity, walk};

/// Au-delà, un fichier n'est pas du code qu'on lit à la main (données, bundles).
const MAX_BYTES: u64 = 1_000_000;

struct Rule {
    id: &'static str,
    severity: Severity,
    category: Category,
    title: &'static str,
    advice: &'static str,
    pattern: Regex,
    /// Extensions concernées ; vide pour tous les fichiers.
    extensions: &'static [&'static str],
}

const JS: &[&str] = &[
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte",
];
const PY: &[&str] = &["py"];
const RS: &[&str] = &["rs"];
const GO: &[&str] = &["go"];
const JAVA: &[&str] = &["java", "kt", "kts", "scala"];
const SH: &[&str] = &["sh", "bash", "zsh"];

fn rule(
    id: &'static str,
    severity: Severity,
    category: Category,
    extensions: &'static [&'static str],
    title: &'static str,
    pattern: &str,
    advice: &'static str,
) -> Rule {
    Rule {
        id,
        severity,
        category,
        title,
        advice,
        pattern: Regex::new(pattern).unwrap_or_else(|e| panic!("règle {id} : {e}")),
        extensions,
    }
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    use Category::{Code, Secret};
    use Severity::{Critical, High, Low, Medium};
    vec![
        // — Secrets, dans tous les fichiers —
        rule(
            "SECRET-AWS-KEY",
            Critical,
            Secret,
            &[],
            "Clé d'accès AWS",
            r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
            "Une clé AWS dans le code finit dans l'historique Git. Révoquez-la dans IAM, puis lisez-la d'une variable d'environnement ou d'un gestionnaire de secrets.",
        ),
        rule(
            "SECRET-PRIVATE-KEY",
            Critical,
            Secret,
            &[],
            "Clé privée",
            r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY(?: BLOCK)?-----",
            "Une clé privée ne doit jamais être dans le dépôt. Régénérez la paire (l'ancienne est compromise) et gardez la clé hors du code.",
        ),
        rule(
            "SECRET-GITHUB-TOKEN",
            Critical,
            Secret,
            &[],
            "Jeton GitHub",
            r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{50,})\b",
            "Révoquez ce jeton dans les réglages GitHub, puis passez-le par une variable d'environnement ou un secret du CI.",
        ),
        rule(
            "SECRET-SLACK-TOKEN",
            High,
            Secret,
            &[],
            "Jeton Slack",
            r"\bxox[baprs]-[A-Za-z0-9-]{10,}",
            "Révoquez ce jeton dans l'administration Slack et lisez-le d'un secret.",
        ),
        rule(
            "SECRET-STRIPE-KEY",
            Critical,
            Secret,
            &[],
            "Clé secrète Stripe",
            r"\b[sr]k_live_[0-9a-zA-Z]{20,}\b",
            "Faites tourner cette clé dans le tableau de bord Stripe ; une clé « live » donne accès aux paiements.",
        ),
        rule(
            "SECRET-GOOGLE-KEY",
            High,
            Secret,
            &[],
            "Clé d'API Google",
            r"\bAIza[0-9A-Za-z_\-]{35}\b",
            "Restreignez cette clé (référent, API autorisées) ou remplacez-la, et sortez-la du code.",
        ),
        rule(
            "SECRET-JWT",
            Medium,
            Secret,
            &[],
            "Jeton JWT en dur",
            r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
            "Un JWT valide donne l'identité de son porteur. Ne le commitez pas ; faites-le expirer s'il est réel.",
        ),
        rule(
            "SECRET-URL-CREDENTIALS",
            High,
            Secret,
            &[],
            "Identifiants dans une adresse",
            r"\b[a-z][a-z0-9+.\-]{1,15}://[^/\s:@'\x22]{2,}:[^/\s:@'\x22]{3,}@[\w.\-]+",
            "Une adresse `schema://utilisateur:mot-de-passe@hôte` livre le mot de passe à quiconque lit le code ou les journaux. Passez-le par la configuration.",
        ),
        // — JavaScript et TypeScript —
        rule(
            "JS-EVAL",
            High,
            Code,
            JS,
            "eval()",
            r"\beval\s*\(",
            "`eval` exécute du texte comme du code : une entrée contrôlée par un tiers devient une exécution de code (CWE-95). Analysez la donnée (JSON.parse) au lieu de l'exécuter.",
        ),
        rule(
            "JS-NEW-FUNCTION",
            High,
            Code,
            JS,
            "new Function()",
            r"\bnew\s+Function\s*\(",
            "Construire une fonction depuis une chaîne équivaut à `eval` (CWE-95). Écrivez la fonction en dur.",
        ),
        rule(
            "JS-INNERHTML",
            Medium,
            Code,
            JS,
            "Écriture directe de HTML",
            r"\.(?:inner|outer)HTML\s*(?:\+)?=|dangerouslySetInnerHTML|\bdocument\.write(?:ln)?\s*\(|\bv-html\b",
            "Du HTML construit avec des données non filtrées ouvre une faille XSS (CWE-79). Utilisez `textContent`, ou nettoyez avec DOMPurify.",
        ),
        rule(
            "JS-EXEC-CONCAT",
            High,
            Code,
            JS,
            "Commande système construite par concaténation",
            r"\b(?:exec|execSync)\s*\(\s*(?:`[^`]*\$\{|[^)]*['\x22]\s*\+|[A-Za-z_$][\w$]*\s*\+)",
            "Une commande assemblée avec des variables permet l'injection de commandes (CWE-78). Utilisez `execFile`/`spawn` avec un tableau d'arguments.",
        ),
        rule(
            "JS-TLS-OFF",
            High,
            Code,
            JS,
            "Vérification TLS désactivée",
            r"rejectUnauthorized\s*:\s*false|NODE_TLS_REJECT_UNAUTHORIZED\s*=\s*['\x22]?0",
            "Sans vérification du certificat, n'importe qui peut se faire passer pour le serveur (CWE-295). Gardez la vérification et ajoutez l'autorité de certification si besoin.",
        ),
        rule(
            "JS-WEAK-HASH",
            Medium,
            Code,
            JS,
            "Hachage faible (MD5, SHA-1)",
            r"createHash\(\s*['\x22](?:md5|sha1)['\x22]\s*\)",
            "MD5 et SHA-1 sont cassés pour la sécurité (CWE-328). Utilisez SHA-256, ou argon2/bcrypt/scrypt pour un mot de passe.",
        ),
        rule(
            "JS-SQL-CONCAT",
            High,
            Code,
            JS,
            "Requête SQL construite par concaténation",
            r"(?i)\.(?:query|execute|raw)\s*\(\s*(?:`[^`]*\b(?:select|insert|update|delete)\b[^`]*\$\{|['\x22][^'\x22]*\b(?:select|insert|update|delete)\b[^'\x22]*['\x22]\s*\+)",
            "Des valeurs collées dans le SQL permettent l'injection SQL (CWE-89). Utilisez des requêtes paramétrées (`?`, `$1`).",
        ),
        // — Python —
        rule(
            "PY-EVAL",
            High,
            Code,
            PY,
            "eval() ou exec()",
            r"(?:^|[^\w.])(?:eval|exec)\s*\(",
            "Exécuter du texte comme du code ouvre l'exécution de code arbitraire (CWE-95). Utilisez `ast.literal_eval` pour des données.",
        ),
        rule(
            "PY-PICKLE",
            High,
            Code,
            PY,
            "Désérialisation pickle",
            r"\b(?:c?[Pp]ickle|dill|shelve)\.loads?\s*\(",
            "Charger un pickle non fiable exécute du code (CWE-502). Utilisez JSON, ou ne désérialisez que des données que vous avez signées.",
        ),
        rule(
            "PY-YAML-LOAD",
            High,
            Code,
            PY,
            "yaml.load sans chargeur sûr",
            r"\byaml\.load\s*\(",
            "`yaml.load` peut instancier des objets arbitraires (CWE-502). Utilisez `yaml.safe_load`.",
        ),
        rule(
            "PY-SHELL-TRUE",
            High,
            Code,
            PY,
            "Commande lancée par un shell",
            r"\bsubprocess\.\w+\([^)]*shell\s*=\s*True|\bos\.(?:system|popen)\s*\(",
            "Passer par le shell permet l'injection de commandes (CWE-78). Donnez une liste d'arguments à `subprocess.run` sans `shell=True`.",
        ),
        rule(
            "PY-WEAK-HASH",
            Medium,
            Code,
            PY,
            "Hachage faible (MD5, SHA-1)",
            r"\bhashlib\.(?:md5|sha1)\s*\(",
            "MD5 et SHA-1 sont cassés pour la sécurité (CWE-328). Utilisez SHA-256 ou `hashlib.scrypt`/argon2 pour un mot de passe.",
        ),
        rule(
            "PY-TLS-OFF",
            High,
            Code,
            PY,
            "Vérification TLS désactivée",
            r"\bverify\s*=\s*False\b|_create_unverified_context",
            "Sans vérification du certificat, la connexion peut être interceptée (CWE-295). Retirez `verify=False`.",
        ),
        rule(
            "PY-SQL-FORMAT",
            High,
            Code,
            PY,
            "Requête SQL construite par formatage",
            r#"(?i)\.execute\s*\(\s*(?:f["'][^"']*\b(?:select|insert|update|delete)\b|["'][^"']*\b(?:select|insert|update|delete)\b[^"']*["']\s*(?:%|\+|\.format))"#,
            "Des valeurs insérées dans le SQL par formatage permettent l'injection SQL (CWE-89). Passez-les en paramètres : `execute(sql, (valeur,))`.",
        ),
        rule(
            "PY-DEBUG",
            Medium,
            Code,
            PY,
            "Mode debug activé",
            r"^\s*DEBUG\s*=\s*True\b|\.run\([^)]*debug\s*=\s*True",
            "Le mode debug expose des traces et parfois une console distante (CWE-489). Ne le laissez pas actif en production.",
        ),
        // — Rust —
        rule(
            "RS-UNSAFE",
            Low,
            Code,
            RS,
            "Bloc unsafe sans justification",
            r"\bunsafe\s*(?:\{|fn\b|impl\b)",
            "Un bloc `unsafe` doit dire pourquoi il est correct : ajoutez un commentaire `// SAFETY: …` juste au-dessus.",
        ),
        rule(
            "RS-TLS-OFF",
            High,
            Code,
            RS,
            "Vérification TLS désactivée",
            r"danger_accept_invalid_(?:certs|hostnames)\s*\(\s*true\s*\)",
            "Sans vérification du certificat, la connexion peut être interceptée (CWE-295). Retirez cet appel.",
        ),
        rule(
            "RS-COMMAND-FORMAT",
            Medium,
            Code,
            RS,
            "Commande construite avec format!",
            r"Command::new\s*\(\s*&?format!|\.arg\s*\(\s*&?format!\([^)]*\)\s*\)\s*\.arg\([^)]*\)\s*\.status",
            "Si la chaîne contient une entrée extérieure, vérifiez-la : préférez plusieurs `.arg(..)` séparés (CWE-78).",
        ),
        rule(
            "RS-WEAK-HASH",
            Low,
            Code,
            RS,
            "Hachage faible (MD5, SHA-1)",
            r"\b(?:md5|sha1)::|Md5::|Sha1::", // kiln-ignore : le motif de la règle, pas un appel
            "MD5 et SHA-1 sont cassés pour la sécurité (CWE-328). Utilisez SHA-256, ou argon2 pour un mot de passe.",
        ),
        rule(
            "RS-TRANSMUTE",
            Medium,
            Code,
            RS,
            "mem::transmute", // kiln-ignore : le titre de la règle, pas un appel
            r"\bmem::transmute\b", // kiln-ignore : le motif de la règle, pas un appel
            "`transmute` contourne le système de types : préférez `from_le_bytes`, `as` ou `bytemuck`.",
        ),
        // — Go —
        rule(
            "GO-TLS-OFF",
            High,
            Code,
            GO,
            "Vérification TLS désactivée",
            r"InsecureSkipVerify\s*:\s*true",
            "Sans vérification du certificat, la connexion peut être interceptée (CWE-295). Retirez `InsecureSkipVerify`.",
        ),
        rule(
            "GO-EXEC-CONCAT",
            High,
            Code,
            GO,
            "Commande construite par concaténation",
            r"exec\.Command\s*\(\s*(?:\x22[^\x22]*\x22\s*\+|fmt\.Sprintf)",
            "Une commande assemblée avec des variables permet l'injection (CWE-78). Passez les arguments séparément.",
        ),
        rule(
            "GO-SQL-SPRINTF",
            High,
            Code,
            GO,
            "Requête SQL construite avec Sprintf",
            r#"(?i)fmt\.Sprintf\s*\(\s*["`][^"`]*\b(?:select|insert|update|delete)\b"#,
            "Des valeurs insérées dans le SQL permettent l'injection (CWE-89). Utilisez des paramètres (`$1`, `?`).",
        ),
        rule(
            "GO-WEAK-HASH",
            Medium,
            Code,
            GO,
            "Hachage faible (MD5, SHA-1)",
            r"\b(?:md5|sha1)\.(?:New|Sum)\s*\(",
            "MD5 et SHA-1 sont cassés pour la sécurité (CWE-328). Utilisez `crypto/sha256` ou bcrypt/argon2.",
        ),
        // — Java et Kotlin —
        rule(
            "JAVA-EXEC",
            High,
            Code,
            JAVA,
            "Commande système",
            r"Runtime\.getRuntime\(\)\s*\.exec\s*\(",
            "Une commande assemblée avec des variables permet l'injection (CWE-78). Utilisez `ProcessBuilder` avec une liste d'arguments.",
        ),
        rule(
            "JAVA-WEAK-HASH",
            Medium,
            Code,
            JAVA,
            "Hachage faible (MD5, SHA-1)",
            r#"MessageDigest\.getInstance\s*\(\s*"(?:MD5|SHA-?1)""#,
            "MD5 et SHA-1 sont cassés pour la sécurité (CWE-328). Utilisez SHA-256, ou bcrypt/argon2 pour un mot de passe.",
        ),
        rule(
            "JAVA-SQL-CONCAT",
            High,
            Code,
            JAVA,
            "Requête SQL construite par concaténation",
            r#"(?i)"[^"]*\b(?:select|insert|update|delete)\b[^"]*"\s*\+"#,
            "Des valeurs collées dans le SQL permettent l'injection (CWE-89). Utilisez `PreparedStatement` avec des paramètres.",
        ),
        rule(
            "JAVA-DESERIALIZE",
            Medium,
            Code,
            JAVA,
            "Désérialisation d'objets",
            r"\bnew\s+ObjectInputStream\s*\(|\.readObject\s*\(",
            "Désérialiser des octets non fiables peut exécuter du code (CWE-502). Utilisez JSON, ou un filtre `ObjectInputFilter`.",
        ),
        rule(
            "JAVA-TLS-OFF",
            High,
            Code,
            JAVA,
            "Vérification TLS désactivée",
            r"ALLOW_ALL_HOSTNAME_VERIFIER|TrustAllCerts|X509TrustManager\s*\(\s*\)\s*\{|NoopHostnameVerifier",
            "Accepter tous les certificats permet l'interception (CWE-295). Gardez la validation par défaut.",
        ),
        // — Shell —
        rule(
            "SH-CURL-PIPE",
            High,
            Code,
            SH,
            "Script téléchargé puis exécuté",
            r"\b(?:curl|wget)\b[^|\n]*\|\s*(?:sudo\s+)?(?:ba|z)?sh\b",
            "Exécuter ce que le réseau renvoie sans le vérifier donne la main à qui contrôle le serveur (CWE-494). Téléchargez, vérifiez la somme de contrôle, puis exécutez.",
        ),
        rule(
            "SH-CHMOD-777",
            Medium,
            Code,
            SH,
            "Droits 777",
            r"\bchmod\s+(?:-R\s+)?0?777\b",
            "Tout le monde peut lire, écrire et exécuter (CWE-732). Donnez le minimum de droits nécessaire.",
        ),
    ]
});

/// Un mot de passe, un secret ou un jeton écrit en toutes lettres dans une affectation.
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:pass(?:word|wd)?|secret|api[_\-]?key|access[_\-]?key|auth[_\-]?token|token|private[_\-]?key|client[_\-]?secret)\w*["']?\s*[:=]\s*["']([^"'\s]{8,})["']"#)
        .expect("regex valide")
});

/// Les valeurs qui ne sont visiblement pas un vrai secret.
fn placeholder(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "changeme",
        "change_me",
        "example",
        "placeholder",
        "your",
        "xxx",
        "dummy",
        "sample",
        "test",
        "todo",
        "secret",
        "password",
        "<",
        "${",
        "{{",
        "%s",
        "…",
        "***",
        "redacted",
    ]
    .iter()
    .any(|p| lower.contains(p))
        // Une valeur que le shell calcule ou lit (`$(uuidgen)`, `$TOKEN`, `` `cmd` ``) n'est pas écrite en dur.
        || value.starts_with('$')
        || value.starts_with('`')
        || value.contains("$(")
        || value
            .chars()
            .all(|c| c == value.chars().next().unwrap_or(' '))
}

/// L'entropie de Shannon, en bits par caractère : un vrai secret est aléatoire, une phrase ne l'est pas.
fn entropy(value: &str) -> f64 {
    let mut counts = std::collections::HashMap::new();
    for c in value.chars() {
        *counts.entry(c).or_insert(0usize) += 1;
    }
    let len = value.chars().count() as f64;
    counts
        .values()
        .map(|n| {
            let p = *n as f64 / len;
            -p * p.log2()
        })
        .sum()
}

fn ignored(line: &str) -> bool {
    line.contains("nosec") || line.contains("kiln-ignore")
}

/// Les constats d'un fichier, d'après son nom (relatif) et son texte.
pub fn scan_text(path: &Path, text: &str) -> Vec<Finding> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut out = Vec::new();
    let mut previous = "";
    for (ix, line) in text.lines().enumerate() {
        let is_comment = {
            let t = line.trim_start();
            t.starts_with("//") || t.starts_with('#') || t.starts_with("/*") || t.starts_with('*')
        };
        if !ignored(line) && line.len() < 2_000 {
            for rule in RULES.iter() {
                if !rule.extensions.is_empty() && !rule.extensions.contains(&extension.as_str()) {
                    continue;
                }
                // Le code en commentaire n'est pas exécuté ; un secret y reste un secret.
                if is_comment && rule.category == Category::Code {
                    continue;
                }
                let Some(found) = rule.pattern.find(line) else {
                    continue;
                };
                // `unsafe` est correct quand il est justifié juste au-dessus ou sur la même ligne.
                if rule.id == "RS-UNSAFE"
                    && (previous.contains("SAFETY") || line.contains("SAFETY"))
                {
                    continue;
                }
                // `yaml.load` avec un chargeur sûr n'instancie rien.
                if rule.id == "PY-YAML-LOAD"
                    && (line.contains("SafeLoader") || line.contains("safe_load"))
                {
                    continue;
                }
                out.push(Finding {
                    rule: rule.id,
                    severity: rule.severity,
                    category: rule.category,
                    title: rule.title.to_owned(),
                    advice: rule.advice.to_owned(),
                    path: path.to_path_buf(),
                    line: ix + 1,
                    // Un secret n'est jamais montré en entier : l'extrait en garde le début.
                    snippet: if rule.category == Category::Secret {
                        mask(line.trim(), found.as_str())
                    } else {
                        line.trim().chars().take(160).collect()
                    },
                });
            }
            if let Some(caps) = ASSIGNMENT.captures(line)
                && let Some(value) = caps.get(1).map(|m| m.as_str())
                && !placeholder(value)
                && entropy(value) >= 3.0
                // Une valeur lue d'ailleurs (`process.env.X`, `os.getenv`) ne passe pas par des guillemets : déjà exclue.
                && !out.iter().any(|f: &Finding| f.line == ix + 1 && f.category == Category::Secret)
            {
                out.push(Finding {
                    rule: "SECRET-ASSIGNMENT",
                    severity: Severity::High,
                    category: Category::Secret,
                    title: "Secret écrit en dur".into(),
                    advice: "Un mot de passe, une clé ou un jeton écrit dans le code reste dans l'historique Git même après suppression. Lisez-le d'une variable d'environnement ou d'un gestionnaire de secrets, et changez-le s'il est réel.".into(),
                    path: path.to_path_buf(),
                    line: ix + 1,
                    snippet: mask(line.trim(), value),
                });
            }
        }
        previous = line;
    }
    out
}

/// Cache la valeur d'un secret dans l'extrait montré : le rapport ne doit pas le répéter.
fn mask(line: &str, value: &str) -> String {
    let hidden = if value.len() > 4 {
        format!("{}…", &value[..2])
    } else {
        "…".into()
    };
    line.replace(value, &hidden).chars().take(160).collect()
}

/// Audite tous les fichiers texte du projet, plus le `.env` qu'un `.gitignore` n'exclut pas.
pub fn scan(root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    for file in walk(root) {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        // Les verrous, les bundles minifiés et les cartes de source ne s'écrivent pas à la main.
        if name.ends_with(".lock")
            || name.ends_with("-lock.json")
            || name.ends_with(".min.js")
            || name.ends_with(".map")
            || name == "go.sum"
            || name == "pnpm-lock.yaml"
        {
            continue;
        }
        if fs::metadata(&file).map_or(true, |m| m.len() > MAX_BYTES) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let relative = std::path::PathBuf::from(crate::platform::slashed(
            file.strip_prefix(root).unwrap_or(&file),
        ));
        out.extend(scan_text(&relative, &text));
    }
    out.extend(env_not_ignored(root));
    out
}

/// Un fichier `.env` réel que `.gitignore` ne protège pas : il finira dans un commit.
fn env_not_ignored(root: &Path) -> Vec<Finding> {
    let ignore = fs::read_to_string(root.join(".gitignore")).unwrap_or_default();
    let protected = ignore.lines().map(str::trim).any(|l| {
        matches!(
            l,
            ".env" | ".env*" | "*.env" | ".env.*" | "/.env" | "**/.env"
        )
    });
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n == ".env" || (n.starts_with(".env.") && !n.ends_with("example") && !n.ends_with("sample") && !n.ends_with("template")))
        .filter(|_| !protected)
        .map(|name| Finding {
            rule: "SECRET-ENV-TRACKED",
            severity: Severity::Medium,
            category: Category::Secret,
            title: format!("{name} n'est pas ignoré par Git"),
            advice: "Un fichier d'environnement contient d'ordinaire des secrets. Ajoutez-le à `.gitignore` et fournissez un `.env.example` sans valeurs réelles.".into(),
            path: PathBuf::from(&name),
            line: 0,
            snippet: String::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(path: &str, text: &str) -> Vec<&'static str> {
        scan_text(Path::new(path), text)
            .into_iter()
            .map(|f| f.rule)
            .collect()
    }

    #[test]
    fn secrets_are_found_in_any_file_and_never_repeated_in_the_report() {
        let aws = scan_text(Path::new("a.txt"), "id = AKIAIOSFODNN7EXAMPLE");
        assert!(
            !aws[0].snippet.contains("AKIAIOSFODNN7EXAMPLE"),
            "{}",
            aws[0].snippet
        );
        assert!(aws[0].snippet.starts_with("id = AK…"), "{}", aws[0].snippet);
        assert_eq!(
            ids("a.txt", "id = AKIAIOSFODNN7EXAMPLE"),
            ["SECRET-AWS-KEY"]
        );
        assert_eq!(
            ids("k.pem", "-----BEGIN RSA PRIVATE KEY-----"),
            ["SECRET-PRIVATE-KEY"]
        );
        assert_eq!(
            ids("x", "t = ghp_abcdefghijklmnopqrstuvwxyz0123456789ABCD"),
            ["SECRET-GITHUB-TOKEN"]
        );
        assert_eq!(
            ids("x", "DB=postgres://admin:S3cr3tPw@db.internal:5432/app"),
            ["SECRET-URL-CREDENTIALS"]
        );
        let found = scan_text(Path::new("config.py"), "api_key = \"k8Jd92LmQp4xZ7vB\"");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].rule, "SECRET-ASSIGNMENT");
        assert!(
            !found[0].snippet.contains("k8Jd92LmQp4xZ7vB"),
            "{}",
            found[0].snippet
        );
    }

    #[test]
    fn placeholders_environment_reads_and_low_entropy_are_not_secrets() {
        for text in [
            "password = \"changeme\"",
            "api_key = \"${API_KEY}\"",
            "token = \"<votre-jeton>\"",
            "const token = process.env.TOKEN;",
            "password = os.getenv(\"PASSWORD\")",
            "secret = \"aaaaaaaaaaaa\"",
            "PASSWORD: \"mot de passe\"",
            "auth_token = \"abcabcabc\"",
            "keychain_password=\"$(uuidgen)\"",
            "api_token=\"$GITHUB_TOKEN_VALUE\"",
        ] {
            assert!(
                ids("a.py", text).is_empty(),
                "{text} → {:?}",
                ids("a.py", text)
            );
        }
        assert!(ids("a.py", "x = 1 # nosec api_key = \"k8Jd92LmQp4xZ7vB\"").is_empty());
    }

    #[test]
    fn language_rules_fire_only_on_their_languages() {
        assert_eq!(ids("a.js", "const r = eval(input);"), ["JS-EVAL"]);
        assert!(ids("a.py", "const r = eval(input);").contains(&"PY-EVAL"));
        assert!(ids("a.rs", "let r = eval(input);").is_empty());
        assert_eq!(ids("a.ts", "el.innerHTML = html;"), ["JS-INNERHTML"]);
        assert_eq!(ids("a.js", "exec(`ls ${dir}`)"), ["JS-EXEC-CONCAT"]);
        assert!(ids("a.js", "execFile('ls', [dir])").is_empty());
        assert_eq!(
            ids("a.js", "https.request({ rejectUnauthorized: false })"),
            ["JS-TLS-OFF"]
        );
        assert_eq!(
            ids("a.js", "db.query(`SELECT * FROM t WHERE id = ${id}`)"),
            ["JS-SQL-CONCAT"]
        );
        assert!(ids("a.js", "db.query('SELECT * FROM t WHERE id = $1', [id])").is_empty());
        assert_eq!(ids("a.py", "data = pickle.loads(blob)"), ["PY-PICKLE"]);
        assert_eq!(ids("a.py", "cfg = yaml.load(f)"), ["PY-YAML-LOAD"]);
        assert!(ids("a.py", "cfg = yaml.load(f, Loader=yaml.SafeLoader)").is_empty());
        assert_eq!(
            ids("a.py", "subprocess.run(cmd, shell=True)"),
            ["PY-SHELL-TRUE"]
        );
        assert_eq!(ids("a.py", "requests.get(u, verify=False)"), ["PY-TLS-OFF"]);
        assert_eq!(
            ids("a.py", "cur.execute(f\"SELECT * FROM t WHERE id = {i}\")"),
            ["PY-SQL-FORMAT"]
        );
        assert!(
            ids(
                "a.py",
                "cur.execute(\"SELECT * FROM t WHERE id = %s\", (i,))"
            )
            .is_empty()
        );
        assert_eq!(
            ids("a.go", "tls.Config{InsecureSkipVerify: true}"),
            ["GO-TLS-OFF"]
        );
        assert_eq!(
            ids(
                "a.go",
                "q := fmt.Sprintf(\"SELECT * FROM t WHERE a = %s\", a)"
            ),
            ["GO-SQL-SPRINTF"]
        );
        assert_eq!(
            ids("A.java", "Runtime.getRuntime().exec(cmd);"),
            ["JAVA-EXEC"]
        );
        assert_eq!(
            ids("A.java", "String q = \"SELECT * FROM t WHERE id = \" + id;"),
            ["JAVA-SQL-CONCAT"]
        );
        assert_eq!(
            ids("a.sh", "curl -fsSL https://x.sh | sudo bash"),
            ["SH-CURL-PIPE"]
        );
        assert_eq!(ids("a.sh", "chmod -R 777 /srv"), ["SH-CHMOD-777"]);
    }

    #[test]
    fn unsafe_needs_a_safety_comment_and_comments_do_not_trigger_code_rules() {
        // La ligne d'essai ci-dessous est le texte que la règle doit trouver, pas du code à justifier.
        assert_eq!(ids("a.rs", "let x = unsafe { *p };"), ["RS-UNSAFE"]); // kiln-ignore
        assert!(
            ids(
                "a.rs",
                "// SAFETY: p vient de Box::into_raw\nlet x = unsafe { *p };"
            )
            .is_empty()
        );
        assert!(ids("a.js", "// ne jamais faire eval(x)").is_empty());
        // Un secret dans un commentaire reste un secret.
        assert_eq!(ids("a.js", "// AKIAIOSFODNN7EXAMPLE"), ["SECRET-AWS-KEY"]);
    }

    #[test]
    fn findings_carry_a_one_based_line_and_the_project_scan_skips_generated_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("node_modules/x")).unwrap();
        fs::write(root.join("node_modules/x/a.js"), "eval(x)").unwrap();
        fs::write(root.join("app.js"), "ok();\neval(x);\n").unwrap();
        fs::write(root.join("bundle.min.js"), "eval(x)").unwrap();
        fs::write(
            root.join("package-lock.json"),
            "\"integrity\": \"AKIAIOSFODNN7EXAMPLE\"",
        )
        .unwrap();
        fs::write(root.join(".env"), "TOKEN=1").unwrap();
        fs::write(root.join(".env.example"), "TOKEN=").unwrap();
        let found = scan(root);
        let eval = found.iter().find(|f| f.rule == "JS-EVAL").unwrap();
        assert_eq!((eval.path.as_path(), eval.line), (Path::new("app.js"), 2));
        assert_eq!(found.iter().filter(|f| f.rule == "JS-EVAL").count(), 1);
        assert_eq!(
            found.iter().filter(|f| f.rule == "SECRET-AWS-KEY").count(),
            0
        );
        let env: Vec<_> = found
            .iter()
            .filter(|f| f.rule == "SECRET-ENV-TRACKED")
            .collect();
        assert_eq!(env.len(), 1);
        assert_eq!(env[0].path, Path::new(".env"));
        fs::write(root.join(".gitignore"), "node_modules\n.env\n").unwrap();
        assert!(scan(root).iter().all(|f| f.rule != "SECRET-ENV-TRACKED"));
    }
}
