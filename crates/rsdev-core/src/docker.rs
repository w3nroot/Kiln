//! Les conteneurs Docker du poste, vus par la ligne de commande `docker`.

use std::process::Stdio;

use crate::task::Task;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub running: bool,
    pub status: String,
    pub ports: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
}

/// Lit la sortie de `docker ps --format '{{json .}}'`, un objet par ligne.
fn parse(text: &str) -> Vec<Container> {
    let mut found: Vec<Container> = text
        .lines()
        .filter_map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).ok()?;
            let field = |name: &str| value[name].as_str().unwrap_or_default().to_owned();
            Some(Container {
                id: value["ID"].as_str()?.to_owned(),
                name: field("Names"),
                image: field("Image"),
                running: value["State"] == "running",
                status: field("Status"),
                ports: field("Ports"),
            })
        })
        .collect();
    // Ceux qui tournent d'abord, puis par nom.
    found.sort_by(|a, b| (!a.running, &a.name).cmp(&(!b.running, &b.name)));
    found
}

fn run(args: &[&str]) -> Result<String, String> {
    let output = crate::platform::command("docker")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "La commande « docker » est introuvable".to_owned())?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(error.lines().next().unwrap_or("échec de docker").to_owned())
}

pub fn list() -> Result<Vec<Container>, String> {
    run(&["ps", "--all", "--format", "{{json .}}"]).map(|text| parse(&text))
}

pub fn act(id: &str, action: Action) -> Result<(), String> {
    let verb = match action {
        Action::Start => "start",
        Action::Stop => "stop",
        Action::Restart => "restart",
    };
    run(&[verb, "--", id]).map(drop)
}

/// Le journal d'un conteneur, suivi en continu.
pub fn logs(container: &Container) -> Task {
    Task {
        dir: None,
        label: format!("docker logs -f {}", container.name),
        program: "docker".into(),
        args: ["logs", "--follow", "--tail", "500", "--", &container.id]
            .map(str::to_owned)
            .to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_containers_come_first() {
        let text = r#"{"ID":"1","Names":"a","State":"exited","Image":"x","Status":"Exited","Ports":""}
pas du json
{"ID":"2","Names":"b","State":"running","Image":"y","Status":"Up","Ports":"80/tcp"}"#;
        let found = parse(text);
        assert_eq!(found.len(), 2);
        assert!(found[0].running && found[0].name == "b");
    }
}
