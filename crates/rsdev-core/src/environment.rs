//! L'environnement de l'application quand elle n'est pas lancée d'un terminal.
//!
//! Ouverte depuis le Finder ou le Dock, elle reçoit un `PATH` réduit : ni `cargo`, ni `npm`.

#[cfg(unix)]
use std::os::unix::process::CommandExt as _;
use std::{
    env, fs,
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

const MARK: &str = "__RSDEV_PATH__";
const PATIENCE: Duration = Duration::from_secs(5);

/// Ajoute au `PATH` celui du shell de connexion. Sans effet depuis un terminal (`TERM` défini).
///
/// # Safety
///
/// Modifie l'environnement du process : à appeler avant de lancer le moindre thread.
// SAFETY: la contrainte est celle de la fonction elle-même, documentée ci-dessus.
pub unsafe fn adopt_login_path() {
    // Windows donne à chaque programme le `PATH` de la personne : rien à aller chercher.
    if cfg!(windows) {
        return;
    }
    if env::var_os("TERM").is_some() {
        return;
    }
    let Some(output) = login_output() else {
        return;
    };
    let current = env::var("PATH").unwrap_or_default();
    if let Some(path) = merge(&output, &current) {
        // SAFETY: l'appelant garantit qu'aucun autre thread ne tourne.
        unsafe { env::set_var("PATH", path) };
    }
}

/// Ce qu'écrit le shell de l'utilisateur, fichiers de démarrage compris.
fn login_output() -> Option<String> {
    let shell = crate::platform::shell().0;
    // Un fichier plutôt qu'un tube : un programme lancé par `.zshrc` garderait le tube ouvert.
    let file = tempfile::NamedTempFile::new().ok()?;
    let mut command = crate::platform::command(shell);
    command
        .args(["-i", "-l", "-c"])
        .arg(format!("printf '{MARK}%s{MARK}' \"$PATH\""))
        .stdin(Stdio::null())
        .stdout(file.reopen().ok()?)
        .stderr(Stdio::null());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().ok()?;
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > PATIENCE {
            child.kill().ok();
            child.wait().ok();
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    fs::read_to_string(file.path()).ok()
}

/// Les dossiers du shell d'abord, puis ceux déjà connus qui n'y sont pas.
fn merge(output: &str, current: &str) -> Option<String> {
    let found = output.split(MARK).nth(1).filter(|p| !p.is_empty())?;
    let mut parts: Vec<&str> = found.split(':').collect();
    for part in current.split(':') {
        if !part.is_empty() && !parts.contains(&part) {
            parts.push(part);
        }
    }
    Some(parts.join(":"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_shell_path_first_and_ignores_its_chatter() {
        let output = format!("bienvenue\n{MARK}/opt/bin:/usr/bin{MARK}");
        assert_eq!(
            merge(&output, "/usr/bin:/bin").as_deref(),
            Some("/opt/bin:/usr/bin:/bin")
        );
        assert_eq!(merge("rien", "/bin"), None);
    }
}
