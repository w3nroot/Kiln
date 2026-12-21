//! Les projets distants par SSH : un miroir local synchronisé avec `rsync`, un terminal sur le serveur, des commandes
//! lancées là-bas.
//!
//! Kiln ne fait pas tourner de serveur sur la machine distante : le dossier distant est copié dans un miroir local
//! (`remotes/` à côté de l'état de Kiln), on l'ouvre comme un projet, et chaque enregistrement renvoie le fichier. Les
//! outils (coloration, serveurs de langage, recherche) travaillent donc sur le miroir, à pleine vitesse. Le dossier
//! `.git`, `node_modules`, `target` et autres dossiers générés ne sont pas copiés : le Git du projet se fait dans le
//! terminal distant.
//!
//! L'authentification ne passe que par les clés et l'agent SSH (`BatchMode`) : un mot de passe ne se demande que dans le
//! terminal, jamais en arrière-plan. `RSDEV_SSH_CONFIG` désigne un autre fichier de configuration SSH que `~/.ssh/config`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};

use crate::task::Task;

/// Un hôte nommé dans la configuration SSH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub alias: String,
    /// « utilisateur@machine:port », ce qu'on sait de la connexion.
    pub detail: String,
}

fn config_path() -> Option<PathBuf> {
    match std::env::var_os("RSDEV_SSH_CONFIG") {
        Some(path) => Some(path.into()),
        None => Some(crate::platform::home()?.join(".ssh/config")),
    }
}

/// Les hôtes d'un fichier de configuration SSH (sans les motifs `*` et `?`, qui ne sont pas des machines).
pub fn parse_hosts(config: &str) -> Vec<Host> {
    struct Current {
        aliases: Vec<String>,
        hostname: String,
        user: String,
        port: String,
    }
    let mut hosts = Vec::new();
    let mut current: Option<Current> = None;
    let flush = |current: Option<Current>, hosts: &mut Vec<Host>| {
        let Some(c) = current else {
            return;
        };
        for alias in c.aliases {
            let mut detail = String::new();
            if !c.user.is_empty() {
                detail.push_str(&c.user);
                detail.push('@');
            }
            detail.push_str(if c.hostname.is_empty() {
                &alias
            } else {
                &c.hostname
            });
            if !c.port.is_empty() {
                detail.push(':');
                detail.push_str(&c.port);
            }
            hosts.push(Host { alias, detail });
        }
    };
    for line in config.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (
                k.to_ascii_lowercase(),
                v.trim_start_matches(['=', ' ', '\t']).trim(),
            ),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                flush(current.take(), &mut hosts);
                let aliases = value
                    .split_whitespace()
                    .filter(|a| !a.contains(['*', '?', '!']))
                    .map(str::to_owned)
                    .collect();
                current = Some(Current {
                    aliases,
                    hostname: String::new(),
                    user: String::new(),
                    port: String::new(),
                });
            }
            "match" => flush(current.take(), &mut hosts),
            "hostname" => {
                if let Some(c) = current.as_mut() {
                    c.hostname = value.to_owned();
                }
            }
            "user" => {
                if let Some(c) = current.as_mut() {
                    c.user = value.to_owned();
                }
            }
            "port" => {
                if let Some(c) = current.as_mut() {
                    c.port = value.to_owned();
                }
            }
            _ => {}
        }
    }
    flush(current.take(), &mut hosts);
    hosts
}

pub fn hosts() -> Vec<Host> {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| parse_hosts(&text))
        .unwrap_or_default()
}

/// Un dossier distant relié à son miroir : écrit dans `.kiln/remote.json` du miroir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    pub host: String,
    /// Chemin absolu sur le serveur.
    pub path: String,
    /// Dossiers ou fichiers de plus à ne pas copier (motifs `rsync`).
    #[serde(default)]
    pub exclude: Vec<String>,
}

const EXCLUDED: [&str; 11] = [
    ".git/",
    "node_modules/",
    "target/",
    ".venv/",
    "venv/",
    "__pycache__/",
    ".gradle/",
    ".idea/",
    ".kiln/",
    ".DS_Store",
    "*.pyc",
];

impl Remote {
    /// Le miroir de ce dossier distant, à côté de l'état de Kiln.
    pub fn mirror(&self) -> PathBuf {
        let base = crate::state::default_path()
            .map(|p| p.with_file_name("remotes"))
            .unwrap_or_else(|| std::env::temp_dir().join("kiln-remotes"));
        let slug: String = format!("{}{}", self.host, self.path)
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        base.join(slug)
    }

    pub fn label(&self) -> String {
        format!("{}:{}", self.host, self.path)
    }

    fn target(&self, relative: &str) -> String {
        let base = self.path.trim_end_matches('/');
        if relative.is_empty() {
            format!("{}:{base}/", self.host)
        } else {
            format!("{}:{base}/{relative}", self.host)
        }
    }

    fn excludes(&self) -> Vec<String> {
        EXCLUDED
            .iter()
            .map(|e| (*e).to_owned())
            .chain(self.exclude.iter().cloned())
            .flat_map(|e| ["--exclude".to_owned(), e])
            .collect()
    }
}

/// Le miroir dont `root` fait partie : lu dans `.kiln/remote.json`.
pub fn load(root: &Path) -> Option<Remote> {
    serde_json::from_str(&std::fs::read_to_string(root.join(".kiln/remote.json")).ok()?).ok()
}

pub fn save(root: &Path, remote: &Remote) -> Result<(), String> {
    let dir = root.join(".kiln");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(remote).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("remote.json"), text + "\n").map_err(|e| e.to_string())
}

/// Les arguments SSH communs. `batch` : jamais de question (pas de mot de passe en arrière-plan).
fn ssh_options(batch: bool) -> Vec<String> {
    let mut options = Vec::new();
    if let Some(config) = std::env::var_os("RSDEV_SSH_CONFIG") {
        options.push("-F".to_owned());
        options.push(config.to_string_lossy().into_owned());
    }
    if batch {
        options.extend(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"].map(str::to_owned));
    }
    options
}

/// Entoure de guillemets simples pour le shell distant.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Un chemin pour le shell distant : `~` reste développé par le serveur, le reste est protégé.
fn remote_path(path: &str) -> String {
    match path {
        "~" => "~".to_owned(),
        _ => match path.strip_prefix("~/") {
            Some(rest) => format!("~/{}", quote(rest)),
            None => quote(path),
        },
    }
}

fn ssh(host: &str, command: &str) -> Result<String, String> {
    let output = crate::platform::command("ssh")
        .args(ssh_options(true))
        .arg(host)
        .arg("--")
        .arg(command)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ssh : {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let text = String::from_utf8_lossy(&output.stderr);
        Err(text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("connexion impossible")
            .to_owned())
    }
}

/// Le chemin absolu d'un dossier du serveur (`~` y est développé).
pub fn resolve(host: &str, path: &str) -> Result<String, String> {
    let out = ssh(host, &format!("cd {} && pwd -P", remote_path(path)))?;
    Ok(out.trim().to_owned())
}

/// Le contenu d'un dossier du serveur : les sous-dossiers (avec `/` final) puis les fichiers.
pub fn list_dir(host: &str, path: &str) -> Result<Vec<String>, String> {
    let out = ssh(host, &format!("cd {} && ls -1Ap", remote_path(path)))?;
    let mut entries: Vec<String> = out
        .lines()
        .map(str::to_owned)
        .filter(|l| !l.is_empty())
        .collect();
    entries.sort_by_key(|e| (!e.ends_with('/'), e.to_lowercase()));
    Ok(entries)
}

fn rsync(args: Vec<String>, cwd: Option<&Path>) -> Result<String, String> {
    let shell = std::iter::once("ssh".to_owned())
        .chain(ssh_options(true))
        .collect::<Vec<_>>()
        .join(" ");
    let mut command = crate::platform::command("rsync");
    command
        .args(["-az", "--stats", "-e", &shell])
        .args(args)
        .stdin(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = command.output().map_err(|e| format!("rsync : {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let text = String::from_utf8_lossy(&output.stderr);
        Err(text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("échec de rsync")
            .to_owned())
    }
}

/// Le nombre de fichiers transférés d'après le bilan de `rsync --stats`.
fn transferred(stats: &str) -> usize {
    stats
        .lines()
        // `rsync` écrit « regular files », `openrsync` (celui de macOS) non.
        .find_map(|l| {
            l.strip_prefix("Number of regular files transferred:")
                .or_else(|| l.strip_prefix("Number of files transferred:"))
        })
        .and_then(|n| n.trim().replace([',', '.'], "").parse().ok())
        .unwrap_or(0)
}

/// Copie le dossier distant dans le miroir (sans rien supprimer des changements locaux). Renvoie le nombre de fichiers
/// reçus.
pub fn pull(remote: &Remote) -> Result<usize, String> {
    let mirror = remote.mirror();
    std::fs::create_dir_all(&mirror).map_err(|e| e.to_string())?;
    let mut args = remote.excludes();
    args.push(remote.target(""));
    args.push(format!("{}/", mirror.display()));
    let stats = rsync(args, None)?;
    save(&mirror, remote)?;
    Ok(transferred(&stats))
}

/// Envoie un fichier du miroir (chemin relatif) au serveur, dossiers créés au besoin.
pub fn push_file(remote: &Remote, relative: &str) -> Result<(), String> {
    if relative.starts_with('/') || relative.split('/').any(|part| part == "..") {
        return Err("chemin hors du projet".into());
    }
    let args = vec![
        "--relative".to_owned(),
        format!("./{relative}"),
        format!("{}:{}/", remote.host, remote.path.trim_end_matches('/')),
    ];
    rsync(args, Some(&remote.mirror())).map(|_| ())
}

/// Envoie tout le miroir ; renvoie le nombre de fichiers envoyés.
pub fn push_all(remote: &Remote) -> Result<usize, String> {
    let mut args = remote.excludes();
    args.push(format!("{}/", remote.mirror().display()));
    args.push(remote.target(""));
    rsync(args, None).map(|s| transferred(&s))
}

/// Un terminal sur le serveur : dans le dossier du projet, ou dans le dossier d'accueil sans projet.
pub fn terminal(host: &str, path: Option<&str>) -> (String, Vec<String>) {
    let mut args = ssh_options(false);
    args.push("-t".into());
    args.push(host.to_owned());
    if let Some(path) = path {
        args.push(format!(
            "cd {} && exec \"${{SHELL:-/bin/sh}}\" -l",
            remote_path(path)
        ));
    }
    ("ssh".into(), args)
}

/// Une commande à lancer sur le serveur, dans le dossier du projet, comme une tâche.
pub fn task(remote: &Remote, command: &str) -> Task {
    let mut args = ssh_options(true);
    args.push(remote.host.clone());
    args.push("--".into());
    args.push(format!("cd {} && {command}", remote_path(&remote.path)));
    Task {
        dir: None,
        label: format!("{} : {command}", remote.host),
        program: "ssh".into(),
        args,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn hosts_come_from_the_ssh_config_without_patterns() {
        let config = "# mes machines\nHost *\n  ServerAliveInterval 30\n\nHost prod web\n  HostName 10.0.0.5\n  User deploy\n  Port 2222\n\nHost dev\n  HostName dev.example.org\n\nHost *.interne !bastion\nHost seul\nMatch host autre\n  User x\n";
        let hosts = parse_hosts(config);
        let aliases: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(aliases, ["prod", "web", "dev", "seul"]);
        assert_eq!(hosts[0].detail, "deploy@10.0.0.5:2222");
        assert_eq!(hosts[2].detail, "dev.example.org");
        assert_eq!(hosts[3].detail, "seul");
    }

    #[test]
    fn shell_quoting_and_remote_paths_keep_tilde_and_quotes_safe() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("l'été"), "'l'\\''été'");
        assert_eq!(remote_path("~"), "~");
        assert_eq!(remote_path("~/mon projet"), "~/'mon projet'");
        assert_eq!(remote_path("/srv/app"), "'/srv/app'");
    }

    #[test]
    fn a_remote_maps_to_a_stable_mirror_and_remote_targets() {
        let remote = Remote {
            host: "prod".into(),
            path: "/srv/mon app/".into(),
            exclude: vec!["*.log".into()],
        };
        let mirror = remote.mirror();
        assert!(
            crate::platform::slashed(&mirror).ends_with("remotes/prod_srv_mon_app_"),
            "{mirror:?}"
        );
        assert_eq!(remote.target(""), "prod:/srv/mon app/");
        assert_eq!(remote.target("src/a.rs"), "prod:/srv/mon app/src/a.rs");
        let excludes = remote.excludes();
        assert!(excludes.contains(&".git/".to_owned()) && excludes.contains(&"*.log".to_owned()));
        // Un chemin qui sort du miroir n'est jamais envoyé.
        assert!(push_file(&remote, "../x").is_err());
        assert!(push_file(&remote, "/etc/passwd").is_err());
    }

    #[test]
    fn the_terminal_and_the_task_run_inside_the_remote_folder() {
        let (program, args) = terminal("prod", Some("/srv/app"));
        assert_eq!(program, "ssh");
        assert!(args.contains(&"-t".to_owned()) && !args.contains(&"BatchMode=yes".to_owned()));
        assert!(args.last().unwrap().starts_with("cd '/srv/app' && exec"));
        let remote = Remote {
            host: "prod".into(),
            path: "/srv/app".into(),
            exclude: Vec::new(),
        };
        let task = task(&remote, "make test");
        assert_eq!(task.program, "ssh");
        assert!(task.args.contains(&"BatchMode=yes".to_owned()));
        assert_eq!(task.args.last().unwrap(), "cd '/srv/app' && make test");
        assert_eq!(
            transferred("Number of regular files transferred: 1,234\n"),
            1234
        );
        assert_eq!(transferred("Number of files transferred: 2\n"), 2);
    }

    /// Contre un vrai serveur SSH : `RSDEV_TEST_SSH="hôte:/dossier/absolu"` (avec `RSDEV_SSH_CONFIG` si besoin). Sans la
    /// variable, le test ne fait rien.
    #[test]
    fn a_real_ssh_server_lists_mirrors_pushes_and_runs() {
        let Ok(target) = std::env::var("RSDEV_TEST_SSH") else {
            return;
        };
        let (host, path) = target.split_once(':').expect("hôte:chemin");
        let remote = Remote {
            host: host.into(),
            path: path.into(),
            exclude: Vec::new(),
        };
        // Le dossier se résout et se liste : sous-dossiers d'abord.
        assert_eq!(
            resolve(host, path).unwrap(),
            std::fs::canonicalize(path).unwrap().to_string_lossy()
        );
        let entries = list_dir(host, path).unwrap();
        assert_eq!(
            entries.first().map(String::as_str),
            Some(".git/"),
            "{entries:?}"
        );
        assert!(entries.contains(&"README.md".to_owned()) && entries.contains(&"src/".to_owned()));
        assert!(list_dir(host, "/n/existe/pas").is_err());
        // Le miroir reçoit les sources, pas les dossiers générés.
        let mirror = remote.mirror();
        let _ = std::fs::remove_dir_all(&mirror);
        let received = pull(&remote).unwrap();
        assert!(received >= 2, "{received}");
        assert_eq!(
            std::fs::read_to_string(mirror.join("src/main.rs"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        assert!(!mirror.join("node_modules").exists() && !mirror.join(".git").exists());
        assert_eq!(load(&mirror), Some(remote.clone()));
        // Un fichier modifié localement part tout seul, un nouveau dossier aussi.
        std::fs::write(mirror.join("src/main.rs"), "fn main() {}\n").unwrap();
        push_file(&remote, "src/main.rs").unwrap();
        assert_eq!(
            std::fs::read_to_string(format!("{path}/src/main.rs")).unwrap(),
            "fn main() {}\n"
        );
        std::fs::create_dir_all(mirror.join("neuf/profond")).unwrap();
        std::fs::write(mirror.join("neuf/profond/a.txt"), "a\n").unwrap();
        push_file(&remote, "neuf/profond/a.txt").unwrap();
        assert_eq!(
            std::fs::read_to_string(format!("{path}/neuf/profond/a.txt")).unwrap(),
            "a\n"
        );
        // Tout renvoyer ne touche pas à ce qui est exclu côté serveur.
        push_all(&remote).unwrap();
        assert!(std::path::Path::new(&format!("{path}/node_modules/x/i.js")).exists());
        // Une commande lancée là-bas, dans le dossier du projet.
        let task = task(&remote, "pwd && ls README.md");
        let out = Command::new(&task.program)
            .args(&task.args)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("README.md"), "{text}");
        let _ = std::fs::remove_dir_all(mirror);
    }

    #[test]
    fn the_remote_link_is_saved_in_the_mirror() {
        let dir = std::env::temp_dir().join(format!("kiln-remote-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load(&dir).is_none());
        let remote = Remote {
            host: "dev".into(),
            path: "/home/x/app".into(),
            exclude: vec!["data/".into()],
        };
        save(&dir, &remote).unwrap();
        assert_eq!(load(&dir), Some(remote));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
