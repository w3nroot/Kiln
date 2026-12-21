//! Les piles Docker Compose du projet : le fichier `compose.yaml` à sa racine, ses services et leur état.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use serde_json::Value;

use crate::task::Task;

/// Les noms que Compose cherche, dans son ordre de préférence.
const FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub image: String,
    /// `running`, `exited`, `created`… ou `absent` si le service est décrit mais pas encore créé.
    pub state: String,
    pub status: String,
    pub ports: String,
}

impl Service {
    pub fn running(&self) -> bool {
        self.state == "running"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
}

/// Le fichier Compose à la racine du dossier, s'il y en a un.
pub fn find_file(dir: &Path) -> Option<PathBuf> {
    FILES
        .iter()
        .map(|name| dir.join(name))
        .find(|p| p.is_file())
}

/// Les ports publiés, « 8080→80/tcp, 5432→5432/tcp », lus des `Publishers` de `docker compose ps`.
fn ports(publishers: &Value) -> String {
    let mut seen: Vec<String> = Vec::new();
    for p in publishers.as_array().into_iter().flatten() {
        let (Some(published), Some(target)) =
            (p["PublishedPort"].as_u64(), p["TargetPort"].as_u64())
        else {
            continue;
        };
        if published == 0 {
            continue;
        }
        let text = format!(
            "{published}→{target}/{}",
            p["Protocol"].as_str().unwrap_or("tcp")
        );
        // IPv4 et IPv6 publient chacun la même ligne : une seule suffit.
        if !seen.contains(&text) {
            seen.push(text);
        }
    }
    seen.join(", ")
}

/// Lit `docker compose ps --format json`, qui donne un objet par ligne (Compose ≥ 2.21) ou un tableau (avant).
pub fn parse_ps(text: &str) -> Vec<Service> {
    let objects: Vec<Value> = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(items)) => items,
        _ => text
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect(),
    };
    objects
        .iter()
        .filter_map(|item| {
            let field = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
            Some(Service {
                name: item["Service"].as_str()?.to_owned(),
                image: field("Image"),
                state: field("State"),
                status: field("Status"),
                ports: ports(&item["Publishers"]),
            })
        })
        .collect()
}

/// Ajoute les services décrits dans le fichier mais jamais créés (absents de `ps`), et trie : ceux qui tournent d'abord.
pub fn merge(defined: &[String], mut present: Vec<Service>) -> Vec<Service> {
    for name in defined {
        if !present.iter().any(|s| &s.name == name) {
            present.push(Service {
                name: name.clone(),
                image: String::new(),
                state: "absent".into(),
                status: "non créé".into(),
                ports: String::new(),
            });
        }
    }
    present.sort_by(|a, b| (!a.running(), &a.name).cmp(&(!b.running(), &b.name)));
    present
}

fn base(file: &Path) -> Vec<String> {
    vec!["compose".into(), "-f".into(), file.display().to_string()]
}

fn run(file: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = crate::platform::command("docker");
    command
        .args(base(file))
        .args(args)
        .stdin(Stdio::null())
        .current_dir(file.parent().unwrap_or(Path::new(".")));
    let output = command
        .output()
        .map_err(|_| "La commande « docker » est introuvable".to_owned())?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let first = error
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("échec de docker compose");
    Err(first.trim().to_owned())
}

/// Les services du fichier avec leur état actuel.
pub fn services(file: &Path) -> Result<Vec<Service>, String> {
    // « --profile * » : les services réservés à un profil sont listés aussi, « non créé » tant qu'on ne les lance pas.
    let defined: Vec<String> = run(file, &["--profile", "*", "config", "--services"])?
        .lines()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let present = parse_ps(&run(file, &["ps", "--all", "--format", "json"])?);
    Ok(merge(&defined, present))
}

/// Démarre, arrête ou redémarre un service.
pub fn act(file: &Path, service: &str, action: Action) -> Result<(), String> {
    let verb = match action {
        Action::Start => "start",
        Action::Stop => "stop",
        Action::Restart => "restart",
    };
    run(file, &[verb, "--", service]).map(drop)
}

fn task(file: &Path, label: &str, args: &[&str]) -> Task {
    Task {
        dir: None,
        label: label.to_owned(),
        program: "docker".into(),
        args: base(file)
            .into_iter()
            .chain(args.iter().map(|a| (*a).to_owned()))
            .collect(),
    }
}

/// `docker compose up -d` : crée et démarre toute la pile. Suivi dans le panneau Exécution, car l'import des images
/// peut durer.
pub fn up(file: &Path) -> Task {
    task(file, "docker compose up -d", &["up", "--detach"])
}

/// `docker compose down` : arrête la pile et supprime ses conteneurs (pas ses volumes).
pub fn down(file: &Path) -> Task {
    task(file, "docker compose down", &["down"])
}

/// Le journal d'un service, ou de toute la pile, suivi en continu.
pub fn logs(file: &Path, service: Option<&str>) -> Task {
    let mut args = vec!["logs", "--follow", "--tail", "200"];
    let label = match service {
        Some(name) => {
            args.extend(["--", name]);
            format!("docker compose logs -f {name}")
        }
        None => "docker compose logs -f".to_owned(),
    };
    task(file, &label, &args)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &str = r#"{"Service":"web","Image":"nginx","State":"running","Status":"Up 2 minutes","Publishers":[{"URL":"0.0.0.0","TargetPort":80,"PublishedPort":8080,"Protocol":"tcp"},{"URL":"::","TargetPort":80,"PublishedPort":8080,"Protocol":"tcp"}]}
{"Service":"db","Image":"postgres:18","State":"exited","Status":"Exited (0) 1 hour ago","Publishers":[{"URL":"","TargetPort":5432,"PublishedPort":0,"Protocol":"tcp"}]}"#;

    #[test]
    fn both_output_formats_of_ps_are_read() {
        let from_lines = parse_ps(LINES);
        assert_eq!(from_lines.len(), 2);
        assert_eq!(from_lines[0].name, "web");
        assert_eq!(from_lines[0].ports, "8080→80/tcp");
        assert_eq!(from_lines[1].ports, "");
        let array = format!("[{}]", LINES.replace('\n', ","));
        assert_eq!(parse_ps(&array), from_lines);
        assert!(parse_ps("pas du json").is_empty());
    }

    #[test]
    fn services_never_created_are_still_listed() {
        let merged = merge(
            &["db".into(), "web".into(), "cache".into()],
            parse_ps(LINES),
        );
        let names: Vec<_> = merged.iter().map(|s| s.name.as_str()).collect();
        // Celui qui tourne d'abord, puis par nom.
        assert_eq!(names, ["web", "cache", "db"]);
        assert_eq!(merged[1].state, "absent");
        assert_eq!(merged[1].status, "non créé");
    }

    /// Contre une vraie pile : `RSDEV_TEST_COMPOSE` donne un `compose.yaml` où `web` et `worker` tournent, et où
    /// `jamais` (sous un profil) n'est pas créé. Sans la variable, le test ne fait rien.
    #[test]
    fn a_real_stack_is_listed_when_docker_is_given() {
        let Some(file) = std::env::var_os("RSDEV_TEST_COMPOSE") else {
            return;
        };
        let found = services(Path::new(&file)).expect("docker compose répond");
        let by = |name: &str| {
            found
                .iter()
                .find(|s| s.name == name)
                .unwrap_or_else(|| panic!("{name} absent"))
        };
        assert!(by("web").running());
        assert_eq!(by("web").ports, "58080→80/tcp");
        assert!(by("worker").running());
        assert_eq!(by("jamais").state, "absent");
        // Arrêter puis relancer un service.
        act(Path::new(&file), "worker", Action::Stop).expect("arrêt");
        let after = services(Path::new(&file)).unwrap();
        assert!(!after.iter().find(|s| s.name == "worker").unwrap().running());
        act(Path::new(&file), "worker", Action::Start).expect("démarrage");
        assert!(
            services(Path::new(&file))
                .unwrap()
                .iter()
                .any(|s| s.name == "worker" && s.running())
        );
    }

    #[test]
    fn the_compose_file_is_found_by_its_usual_names() {
        let dir = std::env::temp_dir().join(format!("kiln-compose-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(find_file(&dir), None);
        std::fs::write(dir.join("docker-compose.yml"), "services: {}\n").unwrap();
        assert_eq!(find_file(&dir), Some(dir.join("docker-compose.yml")));
        std::fs::write(dir.join("compose.yaml"), "services: {}\n").unwrap();
        assert_eq!(find_file(&dir), Some(dir.join("compose.yaml")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tasks_target_the_file_and_the_service() {
        let file = Path::new("/p/compose.yaml");
        let up = up(file);
        assert_eq!(up.program, "docker");
        assert_eq!(
            up.args,
            ["compose", "-f", "/p/compose.yaml", "up", "--detach"]
        );
        let logs = logs(file, Some("web"));
        assert_eq!(logs.args.last().map(String::as_str), Some("web"));
        assert!(logs.args.contains(&"--follow".to_owned()));
        assert_eq!(super::logs(file, None).label, "docker compose logs -f");
    }
}
