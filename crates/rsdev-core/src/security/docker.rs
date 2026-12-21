//! L'audit des fichiers d'infrastructure : Dockerfile, docker-compose et workflows GitHub Actions.
//!
//! Comme pour le code, c'est une lecture par règles : chaque constat dit où, pourquoi et comment corriger.
//! Une ligne qui contient `nosec` ou `kiln-ignore` est ignorée.

use std::{fs, path::Path, sync::LazyLock};

use regex::Regex;

use super::{Category, Finding, Severity, walk};

const MAX_BYTES: u64 = 500_000;

#[allow(clippy::too_many_arguments)] // Un constat se décrit en bloc : la règle, la gravité, le texte et l'endroit.
fn finding(
    rule: &'static str,
    severity: Severity,
    category: Category,
    title: &str,
    advice: &str,
    path: &Path,
    line: usize,
    snippet: &str,
) -> Finding {
    Finding {
        rule,
        severity,
        category,
        title: title.to_owned(),
        advice: advice.to_owned(),
        path: path.to_path_buf(),
        line,
        snippet: snippet.trim().chars().take(160).collect(),
    }
}

fn ignored(line: &str) -> bool {
    line.contains("nosec") || line.contains("kiln-ignore")
}

/// Un nom de fichier de type Dockerfile : `Dockerfile`, `Dockerfile.prod`, `api.Dockerfile`, `Containerfile`.
pub fn is_dockerfile(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "dockerfile"
        || lower == "containerfile"
        || lower.starts_with("dockerfile.")
        || lower.ends_with(".dockerfile")
}

pub fn is_compose(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.starts_with("docker-compose") || lower.starts_with("compose."))
        && (lower.ends_with(".yml") || lower.ends_with(".yaml"))
}

fn is_workflow(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('\\', "/");
    text.contains(".github/workflows/") && (text.ends_with(".yml") || text.ends_with(".yaml"))
}

/// Une instruction Dockerfile : son mot-clé, ses arguments et la ligne où elle commence (continuations `\` jointes).
struct Instruction {
    keyword: String,
    args: String,
    line: usize,
}

fn instructions(text: &str) -> Vec<Instruction> {
    let mut out = Vec::new();
    let mut current: Option<Instruction> = None;
    for (ix, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if current.is_none() && (line.is_empty() || line.starts_with('#')) {
            continue;
        }
        if let Some(open) = current.as_mut() {
            // Un commentaire au milieu d'une continuation est ignoré par Docker.
            if line.starts_with('#') {
                continue;
            }
            open.args.push(' ');
            open.args.push_str(line.trim_end_matches('\\').trim());
        } else {
            let (keyword, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            current = Some(Instruction {
                keyword: keyword.to_ascii_uppercase(),
                args: args.trim_end_matches('\\').trim().to_owned(),
                line: ix + 1,
            });
        }
        if !line.ends_with('\\')
            && let Some(done) = current.take()
        {
            out.push(done);
        }
    }
    out.extend(current);
    out
}

static SECRET_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(pass(?:word|wd)?|secret|token|api[_\-]?key|private[_\-]?key|credential)")
        .expect("regex valide")
});

pub fn audit_dockerfile(path: &Path, text: &str) -> Vec<Finding> {
    use Category::Docker;
    use Severity::{High, Info, Low, Medium};
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let all = instructions(text);
    let mut user: Option<(String, usize)> = None;
    let mut has_healthcheck = false;
    let mut has_from = false;
    let mut stage_aliases: Vec<String> = Vec::new();
    for inst in &all {
        let source = lines.get(inst.line - 1).copied().unwrap_or_default();
        if ignored(source) {
            continue;
        }
        let args = &inst.args;
        let lower = args.to_ascii_lowercase();
        let mut add = |rule: &'static str, severity, title: &str, advice: &str| {
            out.push(finding(
                rule,
                severity,
                Docker,
                title,
                advice,
                path,
                inst.line,
                &format!("{} {}", inst.keyword, args),
            ));
        };
        match inst.keyword.as_str() {
            "FROM" => {
                has_from = true;
                // `FROM [--platform=x] image[:tag|@digest] [AS nom]`
                let words: Vec<&str> = args
                    .split_whitespace()
                    .filter(|w| !w.starts_with("--"))
                    .collect();
                if let Some(image) = words.first() {
                    let is_stage = stage_aliases.iter().any(|a| a.eq_ignore_ascii_case(image));
                    let pinned = image.contains('@');
                    let tag = image
                        .rsplit_once(':')
                        .filter(|(before, _)| !before.contains(':') || before.contains('/'))
                        .map(|(_, t)| t);
                    let tag = if image.contains('/')
                        && image
                            .rsplit('/')
                            .next()
                            .is_some_and(|last| !last.contains(':'))
                    {
                        None
                    } else {
                        tag
                    };
                    if *image != "scratch" && !is_stage && !pinned {
                        match tag {
                            None | Some("latest") => add(
                                "DOCKER-LATEST",
                                Medium,
                                "Image de base sans version précise",
                                "`latest` change sans prévenir : le même Dockerfile donne des images différentes, parfois vulnérables. Fixez une version (`node:22.11-alpine`), idéalement avec son condensé `@sha256:…`.",
                            ),
                            Some(_) => {}
                        }
                    }
                    if let Some(position) = words.iter().position(|w| w.eq_ignore_ascii_case("as"))
                        && let Some(alias) = words.get(position + 1)
                    {
                        stage_aliases.push((*alias).to_owned());
                    }
                }
                // Chaque étape repart avec l'utilisateur de son image de base.
                user = None;
            }
            "USER" => user = Some((args.clone(), inst.line)),
            "HEALTHCHECK" => has_healthcheck = !lower.starts_with("none"),
            "ADD" => {
                let remote = lower.split_whitespace().any(|w| {
                    w.starts_with("http://") || w.starts_with("https://") || w.starts_with("ftp://")
                });
                let archive = [".tar", ".tgz", ".gz", ".xz", ".bz2", ".zip"]
                    .iter()
                    .any(|e| lower.contains(e));
                if remote {
                    add(
                        "DOCKER-ADD-URL",
                        High,
                        "ADD télécharge une adresse distante",
                        "Le contenu n'est pas vérifié. Téléchargez avec `curl`, contrôlez la somme de contrôle (`sha256sum -c`), puis extrayez.",
                    );
                } else if !archive {
                    add(
                        "DOCKER-ADD",
                        Low,
                        "ADD au lieu de COPY",
                        "`ADD` a des effets implicites (extraction, téléchargement). Utilisez `COPY` sauf pour extraire une archive locale.",
                    );
                }
            }
            "ENV" | "ARG" => {
                // `ENV A=b C=d` ou `ENV A b` ; `ARG A=b`.
                let names: Vec<&str> = if args.contains('=') {
                    args.split_whitespace()
                        .filter_map(|p| p.split_once('=').map(|(n, _)| n))
                        .collect()
                } else {
                    args.split_whitespace().take(1).collect()
                };
                for name in names {
                    let value = args
                        .split_whitespace()
                        .find_map(|p| p.strip_prefix(&format!("{name}=")))
                        .unwrap_or_default();
                    // Une variable secrète sans valeur (`ARG TOKEN`) est un argument de construction : elle reste visible dans `docker history`.
                    if SECRET_NAME.is_match(name)
                        && (inst.keyword == "ARG" || !value.trim_matches(['"', '\'']).is_empty())
                    {
                        let has_value = !value.trim_matches(['"', '\'']).is_empty();
                        if inst.keyword == "ENV" || has_value || inst.keyword == "ARG" {
                            add(
                                "DOCKER-SECRET",
                                High,
                                "Secret dans l'image",
                                "Les `ENV` et `ARG` restent lisibles dans les couches (`docker history`, `docker inspect`). Utilisez un secret de construction : `RUN --mount=type=secret,id=…`, ou fournissez-le à l'exécution.",
                            );
                            break;
                        }
                    }
                }
            }
            "EXPOSE" => {
                if lower
                    .split_whitespace()
                    .any(|p| p.split('/').next() == Some("22"))
                {
                    add(
                        "DOCKER-SSH",
                        Medium,
                        "Port SSH exposé",
                        "Un conteneur n'a pas besoin de SSH : utilisez `docker exec`. Un serveur SSH de plus est une surface d'attaque de plus.",
                    );
                }
            }
            "RUN" => {
                if regex_curl_pipe().is_match(args) {
                    add(
                        "DOCKER-CURL-PIPE",
                        High,
                        "Script téléchargé puis exécuté",
                        "Exécuter ce que le réseau renvoie sans le vérifier donne la main à qui contrôle le serveur. Téléchargez, vérifiez la somme de contrôle, puis exécutez.",
                    );
                }
                if lower.contains("chmod")
                    && (lower.contains(" 777")
                        || lower.contains("-r 777")
                        || lower.contains("a+rwx"))
                {
                    add(
                        "DOCKER-CHMOD-777",
                        Medium,
                        "Droits 777",
                        "Tout le monde peut lire, écrire et exécuter. Donnez le minimum nécessaire (`chmod 755` ou `644`) et le bon propriétaire (`COPY --chown`).",
                    );
                }
                if lower.contains("sudo ") {
                    add(
                        "DOCKER-SUDO",
                        Low,
                        "sudo dans une image",
                        "Un Dockerfile s'exécute déjà en root à la construction : `sudo` est inutile, et dans l'image finale il élargit les droits.",
                    );
                }
                if lower.contains("apt-get") || lower.contains("apt ") {
                    let installs = lower.contains(" install");
                    if installs && !lower.contains("--no-install-recommends") {
                        add(
                            "DOCKER-APT-RECOMMENDS",
                            Low,
                            "apt-get sans --no-install-recommends",
                            "Sans cette option, apt installe des paquets « recommandés » inutiles : image plus grosse et plus de surface d'attaque.",
                        );
                    }
                    if installs
                        && !lower.contains("rm -rf /var/lib/apt/lists")
                        && !lower.contains("apt-get clean")
                    {
                        add(
                            "DOCKER-APT-CLEAN",
                            Info,
                            "Cache apt conservé dans l'image",
                            "Ajoutez `&& rm -rf /var/lib/apt/lists/*` dans la même instruction `RUN` pour alléger l'image.",
                        );
                    }
                    if lower.contains("apt-get upgrade") || lower.contains("apt-get dist-upgrade") {
                        add(
                            "DOCKER-APT-UPGRADE",
                            Low,
                            "apt-get upgrade",
                            "Mettre à jour tous les paquets rend la construction non reproductible. Prenez une image de base plus récente à la place.",
                        );
                    }
                    if lower.contains("apt-get update") && !installs && !lower.contains("&&") {
                        add(
                            "DOCKER-APT-UPDATE-ALONE",
                            Low,
                            "apt-get update seul",
                            "Un `update` dans sa propre couche est mis en cache et donne des index périmés. Écrivez-le avec l'`install` : `apt-get update && apt-get install …`.",
                        );
                    }
                }
                if lower.contains("pip install")
                    && !lower.contains("--no-cache-dir")
                    && !lower.contains("-r ")
                    && !lower.contains("==")
                {
                    add(
                        "DOCKER-PIP-UNPINNED",
                        Low,
                        "pip install sans version",
                        "Fixez les versions (`paquet==1.2.3`, ou un fichier de dépendances verrouillé) pour une image reproductible.",
                    );
                }
                if (lower.contains("npm install") || lower.contains("npm i "))
                    && !lower.contains("npm ci")
                    && lower.contains("-g")
                    && !lower.contains('@')
                {
                    add(
                        "DOCKER-NPM-UNPINNED",
                        Low,
                        "npm install -g sans version",
                        "Fixez la version (`npm install -g paquet@1.2.3`) pour une image reproductible.",
                    );
                }
            }
            _ => {}
        }
    }
    if has_from {
        match &user {
            None => out.push(finding(
                "DOCKER-ROOT",
                High,
                Docker,
                "Le conteneur tourne en root",
                "Sans `USER`, le processus est root : une faille dans l'application donne les pleins pouvoirs dans le conteneur. Créez un utilisateur (`RUN adduser -D app`) puis `USER app`.",
                path,
                0,
                "",
            )),
            Some((name, line)) if matches!(name.split(':').next().map(str::trim), Some("root" | "0")) => out.push(finding(
                "DOCKER-ROOT",
                High,
                Docker,
                "Le conteneur tourne en root",
                "Le dernier `USER` est root. Terminez par un utilisateur sans privilèges.",
                path,
                *line,
                &format!("USER {name}"),
            )),
            _ => {}
        }
        if !has_healthcheck {
            out.push(finding(
                "DOCKER-NO-HEALTHCHECK",
                Info,
                Docker,
                "Pas de HEALTHCHECK",
                "Sans `HEALTHCHECK`, l'orchestrateur ne sait pas si le service répond vraiment.",
                path,
                0,
                "",
            ));
        }
    }
    out
}

fn regex_curl_pipe() -> &'static Regex {
    static CURL_PIPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:curl|wget)\b[^|;&]*\|\s*(?:sudo\s+)?(?:ba|z|da)?sh\b")
            .expect("regex valide")
    });
    &CURL_PIPE
}

/// docker-compose : lu ligne à ligne (la mise en forme YAML de compose est assez régulière pour ça).
pub fn audit_compose(path: &Path, text: &str) -> Vec<Finding> {
    use Category::Compose;
    use Severity::{High, Low, Medium};
    let mut out = Vec::new();
    let mut section = String::new();
    let mut section_indent = 0usize;
    for (ix, raw) in text.lines().enumerate() {
        if ignored(raw) {
            continue;
        }
        let line = raw.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let number = ix + 1;
        let mut add = |rule: &'static str, severity, title: &str, advice: &str| {
            out.push(finding(
                rule, severity, Compose, title, advice, path, number, line,
            ));
        };
        let indent = raw.len() - raw.trim_start().len();
        let is_item = line.starts_with('-');
        // Une section s'ouvre sur `clé:` sans valeur et dure tant que les lignes suivantes sont plus indentées.
        if !is_item && indent <= section_indent {
            section.clear();
        }
        if !is_item && let Some(key) = line.strip_suffix(':') {
            section = key.to_owned();
            section_indent = indent;
        }
        let item = line
            .trim_start_matches('-')
            .trim()
            .trim_matches(['"', '\'']);
        if line.starts_with("privileged:") && line.contains("true") {
            add(
                "COMPOSE-PRIVILEGED",
                High,
                "Conteneur privilégié",
                "`privileged: true` donne accès à tous les périphériques de l'hôte et désactive l'isolation : une évasion devient triviale. Ajoutez seulement les capacités nécessaires (`cap_add`).",
            );
        }
        if line.starts_with("network_mode:") && line.contains("host") {
            add(
                "COMPOSE-HOST-NETWORK",
                Medium,
                "Réseau de l'hôte",
                "`network_mode: host` supprime l'isolation réseau : le conteneur voit et atteint tous les ports de l'hôte. Publiez seulement les ports utiles.",
            );
        }
        if line.starts_with("pid:") && line.contains("host") {
            add(
                "COMPOSE-HOST-PID",
                High,
                "Processus de l'hôte visibles",
                "`pid: host` laisse le conteneur voir et signaler tous les processus de l'hôte.",
            );
        }
        if item.contains("/var/run/docker.sock") || item.contains("/run/docker.sock") {
            add(
                "COMPOSE-DOCKER-SOCK",
                High,
                "Socket Docker monté",
                "Qui accède à `docker.sock` contrôle l'hôte (il peut lancer un conteneur privilégié). Évitez-le, ou passez par un proxy de socket en lecture seule.",
            );
        }
        if section == "volumes"
            && (item.starts_with("/:")
                || item.starts_with("/etc:")
                || item.starts_with("/root")
                || item.starts_with("/proc")
                || item.starts_with("/sys"))
        {
            add(
                "COMPOSE-SENSITIVE-MOUNT",
                High,
                "Dossier sensible de l'hôte monté",
                "Monter la racine ou `/etc`, `/root`, `/proc`, `/sys` expose l'hôte. Montez seulement le dossier de données nécessaire, en lecture seule (`:ro`).",
            );
        }
        if section == "cap_add" && matches!(item, "ALL" | "SYS_ADMIN" | "NET_ADMIN" | "SYS_PTRACE")
        {
            add(
                "COMPOSE-CAP-ADD",
                High,
                "Capacité Linux dangereuse",
                "Cette capacité donne des pouvoirs proches de root sur l'hôte. N'ajoutez que celles dont le service a vraiment besoin.",
            );
        }
        if section == "security_opt"
            && (item.contains("seccomp=unconfined") || item.contains("apparmor=unconfined"))
        {
            add(
                "COMPOSE-UNCONFINED",
                High,
                "Profil de sécurité désactivé",
                "`unconfined` retire le filtrage des appels système : gardez le profil par défaut.",
            );
        }
        if section == "ports" && is_item {
            // `"8080:80"` expose sur toutes les interfaces ; `"127.0.0.1:8080:80"` seulement sur la machine.
            let published = item.split('/').next().unwrap_or(item);
            let fields = published.split(':').count();
            let ip = published.split(':').next().unwrap_or_default();
            let sensitive = [
                "5432", "3306", "27017", "6379", "9200", "1433", "11211", "2375", "5984",
            ];
            let host_port = match fields {
                2 => published.split(':').next(),
                3 => published.split(':').nth(1),
                _ => None,
            };
            if fields >= 2 && (fields == 2 || ip == "0.0.0.0") {
                if host_port.is_some_and(|p| sensitive.contains(&p)) {
                    add(
                        "COMPOSE-DB-EXPOSED",
                        High,
                        "Base de données publiée sur toutes les interfaces",
                        "Le port est joignable depuis le réseau, pas seulement depuis cette machine. Publiez sur `127.0.0.1:port:port`, ou ne le publiez pas (les autres services passent par le réseau compose).",
                    );
                } else {
                    add(
                        "COMPOSE-PORT-ALL",
                        Low,
                        "Port publié sur toutes les interfaces",
                        "Ajoutez `127.0.0.1:` devant le port si seul cet ordinateur doit y accéder.",
                    );
                }
            }
        }
        if is_secret_assignment(line) && matches!(section.as_str(), "environment" | "args") {
            add(
                "COMPOSE-SECRET",
                High,
                "Secret écrit dans le fichier compose",
                "Ce fichier est versionné. Utilisez `env_file` (non commité), une variable `${NOM}` ou les `secrets:` de compose.",
            );
        }
        if line.starts_with("image:") {
            let image = line
                .trim_start_matches("image:")
                .trim()
                .trim_matches(['"', '\'']);
            if !image.contains('@') && !image.starts_with("${") && !image.contains("$") {
                let last = image.rsplit('/').next().unwrap_or(image);
                if !last.contains(':') || last.ends_with(":latest") {
                    add(
                        "COMPOSE-LATEST",
                        Medium,
                        "Image sans version précise",
                        "Fixez une version (`postgres:16.4`) : `latest` change sans prévenir.",
                    );
                }
            }
        }
    }
    out
}

/// `CLE: valeur` ou `- CLE=valeur` avec un nom de secret et une valeur écrite en dur (ni `${…}`, ni vide).
fn is_secret_assignment(line: &str) -> bool {
    let item = line.trim_start_matches('-').trim();
    let Some((name, value)) = item.split_once('=').or_else(|| item.split_once(':')) else {
        return false;
    };
    let value = value.trim().trim_matches(['"', '\'']);
    SECRET_NAME.is_match(name)
        && !name.to_ascii_lowercase().ends_with("_file")
        && value.len() >= 4
        && !value.contains('$')
        && !value.contains('<')
        && !value.eq_ignore_ascii_case("changeme")
}

/// GitHub Actions : injection par les entrées de l'événement, actions non épinglées, droits trop larges.
pub fn audit_workflow(path: &Path, text: &str) -> Vec<Finding> {
    use Category::Workflow;
    use Severity::{Critical, High, Low, Medium};
    static USES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*-?\s*uses:\s*([^\s#]+)").expect("regex valide"));
    static INJECTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\$\{\{\s*(?:github\.event\.(?:issue|pull_request|comment|review|review_comment|head_commit|pages|commits)\b[^}]*\.(?:title|body|name|label|message|email|ref|head_ref|default_branch)|github\.head_ref|github\.event\.workflow_run\.(?:head_branch|head_commit\.message))")
            .expect("regex valide")
    });
    let mut out = Vec::new();
    let mut in_run = false;
    let mut run_indent = 0usize;
    let mut has_permissions = false;
    let mut pull_request_target: Option<usize> = None;
    let mut checks_out_head = false;
    for (ix, raw) in text.lines().enumerate() {
        let number = ix + 1;
        let line = raw.trim();
        let indent = raw.len() - raw.trim_start().len();
        if ignored(raw) {
            continue;
        }
        if line.starts_with("permissions:") {
            has_permissions = true;
            if line.contains("write-all") {
                out.push(finding("WORKFLOW-WRITE-ALL", High, Workflow, "Droits d'écriture sur tout", "`permissions: write-all` donne au jeton tous les droits. Listez seulement ceux qu'il faut (`contents: read`).", path, number, line));
            }
        }
        if line.contains("pull_request_target") && pull_request_target.is_none() {
            pull_request_target = Some(number);
        }
        if line.contains("github.event.pull_request.head")
            && (line.contains("ref:") || line.contains("repository:"))
        {
            checks_out_head = true;
        }
        if let Some(caps) = USES.captures(raw) {
            let action = &caps[1];
            // Les actions locales (`./`) et les images Docker épinglées par condensé sont sûres ; le reste doit l'être par SHA.
            let pinned = action
                .rsplit_once('@')
                .is_some_and(|(_, r)| r.len() == 40 && r.chars().all(|c| c.is_ascii_hexdigit()));
            if !action.starts_with("./") && !action.starts_with("docker://") && !pinned {
                let (severity, hint) = if action.starts_with("actions/")
                    || action.starts_with("github/")
                {
                    (Low, "Même une action officielle gagne à être épinglée.")
                } else {
                    (
                        Medium,
                        "Une action tierce modifiée par son auteur (ou son compte volé) s'exécute avec vos secrets.",
                    )
                };
                out.push(finding("WORKFLOW-UNPINNED", severity, Workflow, "Action non épinglée sur un commit", &format!("{hint} Remplacez la version par le SHA complet du commit (`uses: {}@<sha de 40 caractères> # v4`).", action.split('@').next().unwrap_or(action)), path, number, line));
            }
        }
        // Le texte d'une étape `run:` : une expression `${{ }}` y est collée telle quelle dans le shell.
        if let Some(rest) = line.trim_start_matches("- ").strip_prefix("run:") {
            in_run = true;
            run_indent = indent;
            if INJECTION.is_match(rest) {
                out.push(finding("WORKFLOW-INJECTION", Critical, Workflow, "Injection de commande par l'événement", "Le titre, le corps ou le nom de branche est écrit tel quel dans le script : un attaquant le contrôle (`a\"; curl …|sh; \"`). Passez-le par une variable d'environnement (`env: TITRE: ${{ … }}`) et lisez `\"$TITRE\"`.", path, number, line));
            }
            if !rest.trim().is_empty()
                && rest.trim() != "|"
                && rest.trim() != ">"
                && !rest.trim().starts_with('|')
                && !rest.trim().starts_with('>')
            {
                in_run = false;
            }
        } else if in_run {
            if !line.is_empty() && indent <= run_indent {
                in_run = false;
            } else if INJECTION.is_match(line) {
                out.push(finding("WORKFLOW-INJECTION", Critical, Workflow, "Injection de commande par l'événement", "Le titre, le corps ou le nom de branche est écrit tel quel dans le script : un attaquant le contrôle (`a\"; curl …|sh; \"`). Passez-le par une variable d'environnement (`env: TITRE: ${{ … }}`) et lisez `\"$TITRE\"`.", path, number, line));
            }
        }
        if (line.contains("ACTIONS_ALLOW_UNSECURE_COMMANDS") && line.contains("true"))
            || line.contains("::set-env")
            || line.contains("::add-path")
        {
            out.push(finding("WORKFLOW-UNSECURE-COMMANDS", High, Workflow, "Commandes de workflow dépréciées", "`set-env` et `add-path` permettent l'injection d'environnement. Écrivez dans `$GITHUB_ENV` / `$GITHUB_PATH`.", path, number, line));
        }
        if regex_curl_pipe().is_match(line) {
            out.push(finding("WORKFLOW-CURL-PIPE", High, Workflow, "Script téléchargé puis exécuté", "Exécuter ce que le réseau renvoie sans le vérifier donne la main à qui contrôle le serveur. Téléchargez, vérifiez la somme de contrôle, puis exécutez.", path, number, line));
        }
    }
    if let (Some(line), true) = (pull_request_target, checks_out_head) {
        out.push(finding("WORKFLOW-PWN-REQUEST", Critical, Workflow, "pull_request_target qui exécute le code de la PR", "Ce déclencheur a accès aux secrets, et le workflow récupère le code de la branche de la PR : un contributeur externe peut les voler. Séparez la construction (sans secret) du commentaire (avec).", path, line, "pull_request_target"));
    }
    if !has_permissions {
        out.push(finding("WORKFLOW-NO-PERMISSIONS", Low, Workflow, "Droits du jeton non limités", "Sans bloc `permissions:`, le jeton reçoit les droits par défaut du dépôt, souvent trop larges. Ajoutez `permissions: contents: read` en haut du fichier.", path, 0, ""));
    }
    out
}

/// Audite tous les Dockerfile, fichiers compose et workflows du projet.
pub fn scan(root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    for file in walk(root) {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        let relative = std::path::PathBuf::from(crate::platform::slashed(
            file.strip_prefix(root).unwrap_or(&file),
        ));
        let audit: fn(&Path, &str) -> Vec<Finding> = if is_dockerfile(&name) {
            audit_dockerfile
        } else if is_compose(&name) {
            audit_compose
        } else if is_workflow(&relative) {
            audit_workflow
        } else {
            continue;
        };
        if fs::metadata(&file).map_or(true, |m| m.len() > MAX_BYTES) {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&file) {
            out.extend(audit(&relative, &text));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn ids(findings: Vec<Finding>) -> Vec<&'static str> {
        findings.into_iter().map(|f| f.rule).collect()
    }

    fn docker(text: &str) -> Vec<&'static str> {
        ids(audit_dockerfile(Path::new("Dockerfile"), text))
    }

    #[test]
    fn dockerfile_names_are_recognised() {
        for name in [
            "Dockerfile",
            "dockerfile",
            "Dockerfile.prod",
            "api.Dockerfile",
            "Containerfile",
        ] {
            assert!(is_dockerfile(name), "{name}");
        }
        assert!(!is_dockerfile("docker-compose.yml"));
        assert!(is_compose("docker-compose.override.yml") && is_compose("compose.yaml"));
        assert!(!is_compose("compose.txt"));
    }

    #[test]
    fn a_careless_dockerfile_gets_the_expected_findings() {
        let found = docker(
            "FROM node:latest\nENV API_KEY=abcd1234efgh\nADD https://x.sh/i.sh /i.sh\nRUN curl -fsSL https://x.sh | sh\nRUN apt-get update && apt-get install -y curl\nEXPOSE 22 8080\nRUN chmod -R 777 /app\n",
        );
        for expected in [
            "DOCKER-LATEST",
            "DOCKER-SECRET",
            "DOCKER-ADD-URL",
            "DOCKER-CURL-PIPE",
            "DOCKER-APT-RECOMMENDS",
            "DOCKER-APT-CLEAN",
            "DOCKER-SSH",
            "DOCKER-CHMOD-777",
            "DOCKER-ROOT",
            "DOCKER-NO-HEALTHCHECK",
        ] {
            assert!(found.contains(&expected), "{expected} absent de {found:?}");
        }
    }

    #[test]
    fn a_careful_dockerfile_is_clean() {
        let found = docker(
            "# syntax=docker/dockerfile:1\nFROM rust:1.82-slim AS build\nWORKDIR /src\nCOPY . .\nRUN cargo build --release\n\nFROM debian:12.7-slim\nRUN apt-get update \\\n && apt-get install -y --no-install-recommends ca-certificates \\\n && rm -rf /var/lib/apt/lists/*\nCOPY --from=build /src/target/release/app /usr/local/bin/app\nUSER 10001\nHEALTHCHECK CMD [\"app\", \"--ping\"]\nENTRYPOINT [\"app\"]\n",
        );
        assert!(found.is_empty(), "{found:?}");
        // Une étape nommée n'est pas une image : `FROM build` ne demande pas de version.
        assert!(
            !docker("FROM alpine:3.20 AS build\nFROM build\nUSER app\nHEALTHCHECK NONE")
                .contains(&"DOCKER-LATEST")
        );
        assert!(!docker("FROM alpine@sha256:abcdef\nUSER app").contains(&"DOCKER-LATEST"));
        assert!(!docker("FROM scratch\nUSER app").contains(&"DOCKER-LATEST"));
        assert!(docker("FROM ubuntu\nUSER app").contains(&"DOCKER-LATEST"));
        assert!(docker("FROM registry.local:5000/team/app\nUSER app").contains(&"DOCKER-LATEST"));
        assert!(
            !docker("FROM registry.local:5000/team/app:2.1\nUSER app").contains(&"DOCKER-LATEST")
        );
    }

    #[test]
    fn root_is_judged_on_the_last_user_of_the_last_stage() {
        assert!(
            docker("FROM a:1\nUSER root\nRUN x\nUSER app")
                .iter()
                .all(|r| *r != "DOCKER-ROOT")
        );
        let found = ids(audit_dockerfile(
            Path::new("Dockerfile"),
            "FROM a:1\nUSER app\nUSER root\n",
        ));
        assert!(found.contains(&"DOCKER-ROOT"));
        let findings = audit_dockerfile(
            Path::new("Dockerfile"),
            "FROM a:1\nRUN x\nRUN curl x | bash # nosec\n",
        );
        assert!(findings.iter().all(|f| f.rule != "DOCKER-CURL-PIPE"));
        let multi = audit_dockerfile(
            Path::new("Dockerfile"),
            "FROM a:1\nRUN apt-get install -y \\\n   curl\n",
        );
        let install = multi
            .iter()
            .find(|f| f.rule == "DOCKER-APT-RECOMMENDS")
            .unwrap();
        assert_eq!(
            install.line, 2,
            "la ligne de départ de l'instruction multi-lignes"
        );
    }

    #[test]
    fn compose_flags_privileges_exposed_ports_and_secrets() {
        let found = ids(audit_compose(
            Path::new("docker-compose.yml"),
            "services:\n  db:\n    image: postgres\n    privileged: true\n    network_mode: host\n    ports:\n      - \"5432:5432\"\n      - \"127.0.0.1:8080:80\"\n      - \"9000:9000\"\n    volumes:\n      - /var/run/docker.sock:/var/run/docker.sock\n      - ./data:/data\n    cap_add:\n      - SYS_ADMIN\n    environment:\n      POSTGRES_PASSWORD: hunter2hunter2\n      TZ: UTC\n",
        ));
        for expected in [
            "COMPOSE-PRIVILEGED",
            "COMPOSE-HOST-NETWORK",
            "COMPOSE-DB-EXPOSED",
            "COMPOSE-PORT-ALL",
            "COMPOSE-DOCKER-SOCK",
            "COMPOSE-CAP-ADD",
            "COMPOSE-SECRET",
            "COMPOSE-LATEST",
        ] {
            assert!(found.contains(&expected), "{expected} absent de {found:?}");
        }
        assert_eq!(
            found.iter().filter(|r| **r == "COMPOSE-PORT-ALL").count(),
            1,
            "127.0.0.1 est sûr : {found:?}"
        );
        let clean = ids(audit_compose(
            Path::new("compose.yaml"),
            "services:\n  app:\n    image: nginx:1.27\n    ports:\n      - \"127.0.0.1:8080:80\"\n    environment:\n      DB_PASSWORD: ${DB_PASSWORD}\n      DB_PASSWORD_FILE: /run/secrets/db\n",
        ));
        assert!(clean.is_empty(), "{clean:?}");
    }

    #[test]
    fn workflows_catch_injection_unpinned_actions_and_pwn_requests() {
        let found = ids(audit_workflow(
            Path::new(".github/workflows/ci.yml"),
            "on: pull_request_target\njobs:\n  b:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n        with:\n          ref: ${{ github.event.pull_request.head.sha }}\n      - uses: evil/action@main\n      - run: echo \"${{ github.event.pull_request.title }}\"\n      - run: |\n          echo ${{ github.head_ref }}\n",
        ));
        for expected in [
            "WORKFLOW-INJECTION",
            "WORKFLOW-UNPINNED",
            "WORKFLOW-PWN-REQUEST",
            "WORKFLOW-NO-PERMISSIONS",
        ] {
            assert!(found.contains(&expected), "{expected} absent de {found:?}");
        }
        assert_eq!(
            found.iter().filter(|r| **r == "WORKFLOW-INJECTION").count(),
            2
        );
        let sha = "a".repeat(40);
        let clean = ids(audit_workflow(
            Path::new(".github/workflows/ci.yml"),
            &format!(
                "on: push\npermissions:\n  contents: read\njobs:\n  b:\n    steps:\n      - uses: actions/checkout@{sha} # v4\n      - uses: ./local\n      - run: echo \"${{{{ github.sha }}}}\"\n      - run: echo \"$TITLE\"\n        env:\n          TITLE: ${{{{ github.event.issue.title }}}}\n"
            ),
        ));
        assert!(clean.is_empty(), "{clean:?}");
    }

    #[test]
    fn the_project_scan_finds_each_kind_of_file_and_skips_installed_packages() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |name: &str, text: &str| {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("Dockerfile", "FROM node\n");
        write("deploy/api.Dockerfile", "FROM node:22\nUSER node\n");
        write(
            "docker-compose.yml",
            "services:\n  a:\n    privileged: true\n",
        );
        write(".github/workflows/ci.yml", "on: push\n");
        write("node_modules/x/Dockerfile", "FROM node\n");
        let found = scan(root);
        let files: std::collections::BTreeSet<PathBuf> =
            found.iter().map(|f| f.path.clone()).collect();
        assert!(files.contains(Path::new("Dockerfile")));
        assert!(files.contains(Path::new("deploy/api.Dockerfile")));
        assert!(files.contains(Path::new("docker-compose.yml")));
        assert!(files.contains(Path::new(".github/workflows/ci.yml")));
        assert!(!files.iter().any(|p| p.starts_with("node_modules")));
    }
}
