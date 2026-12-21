//! Les mises à jour de Kiln : chercher la dernière publication GitHub, télécharger son archive, la vérifier, puis
//! remplacer l'application et la relancer (avec retour à l'ancienne si la nouvelle ne démarre pas).
//!
//! La confiance vient de deux endroits. Le manifeste `kiln-manifest.json` est signé (Ed25519) sur la machine qui
//! publie ; sa clé publique est inscrite dans l'application (`assets/update-key.pub`). Et l'aide d'installation exige
//! la même équipe Apple que celle de l'application en place. Sans aucune des deux (clé non créée, application signée
//! « ad hoc »), rien ne s'installe tout seul : l'archive est seulement téléchargée.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Le dépôt des publications, tel que `Cargo.toml` le déclare.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// `propriétaire/dépôt` à partir de l'adresse du dépôt.
pub fn slug(url: &str) -> Option<&str> {
    let rest = url
        .split_once("github.com/")?
        .1
        .trim_end_matches('/')
        .trim_end_matches(".git");
    (rest.matches('/').count() == 1).then_some(rest)
}

/// Les trois nombres d'une version (`v1.2.3`, `1.2.3-beta.1`), et si c'est une préversion.
pub fn parse_version(text: &str) -> Option<([u64; 3], bool)> {
    let text = text.trim().trim_start_matches(['v', 'V']);
    let (numbers, pre) = match text.split_once(['-', '+']) {
        Some((n, rest)) => (n, text.contains('-') && !rest.is_empty()),
        None => (text, false),
    };
    let mut parts = numbers.split('.');
    let mut out = [0u64; 3];
    for slot in &mut out {
        *slot = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    }
    parts.next().is_none().then_some((out, pre))
}

/// Vrai si `candidate` est strictement plus récente que `current` (une préversion précède la version finale).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some((a, pre_a)), Some((b, pre_b))) => (a, !pre_a) > (b, !pre_b),
        _ => false,
    }
}

/// Le fichier posé par le `.msi`, le `.deb` et le `.rpm` à côté du programme : une installation, et son format.
const FORMAT_MARK: &str = "PAQUET";

/// La forme sous laquelle Kiln est installé : elle choisit le fichier d'une publication et la façon de le poser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `Kiln.app`, remplacée à sa place.
    Mac,
    /// Posé par l'installeur, qu'on rejoue sans questions.
    Windows,
    /// Paquet Debian ou Ubuntu : seul l'administrateur le remplace.
    Deb(&'static str),
    /// Paquet Fedora ou openSUSE : de même.
    Rpm(&'static str),
}

impl Target {
    pub fn current() -> Self {
        let arm = cfg!(target_arch = "aarch64");
        if cfg!(target_os = "macos") {
            return Self::Mac;
        }
        if cfg!(windows) {
            return Self::Windows;
        }
        // Chaque paquet Linux pose à côté du programme le nom de son format.
        let format = std::env::current_exe()
            .ok()
            .and_then(|exe| std::fs::read_to_string(exe.with_file_name(FORMAT_MARK)).ok());
        if format.is_some_and(|f| f.trim() == "rpm") {
            Self::Rpm(if arm { "aarch64" } else { "x86_64" })
        } else {
            Self::Deb(if arm { "arm64" } else { "amd64" })
        }
    }

    /// La fin du nom de son fichier, telle que les scripts de paquets l'écrivent.
    pub fn suffix(self) -> String {
        match self {
            Self::Mac => "macos-arm64.zip".into(),
            Self::Windows => "windows-x64.msi".into(),
            Self::Deb(arch) => format!("_{arch}.deb"),
            Self::Rpm(arch) => format!(".{arch}.rpm"),
        }
    }

    /// Le manifeste signé qui décrit ce fichier. Celui du Mac garde son premier nom.
    pub fn manifest(self) -> String {
        match self {
            Self::Mac => MANIFEST.into(),
            Self::Windows => "kiln-manifest-windows-x64.json".into(),
            Self::Deb(arch) => format!("kiln-manifest-deb-{arch}.json"),
            Self::Rpm(arch) => format!("kiln-manifest-rpm-{arch}.json"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub url: String,
    /// Le fichier de ce système, son empreinte et son manifeste signé, s'ils sont joints.
    pub archive: Option<String>,
    pub sha256: Option<String>,
    pub manifest: Option<String>,
    /// Les adresses de téléchargement, par nom : pour un dépôt public, sans `gh`.
    pub urls: Vec<(String, String)>,
}

impl Release {
    pub fn newer_than_current(&self) -> bool {
        is_newer(&self.tag, CURRENT)
    }
}

pub fn parse_release(json: &Value) -> Result<Release, String> {
    parse_release_for(json, Target::current())
}

pub fn parse_release_for(json: &Value, target: Target) -> Result<Release, String> {
    let tag = json["tag_name"]
        .as_str()
        .ok_or("réponse sans « tag_name »")?
        .to_owned();
    let assets: Vec<&str> = json["assets"]
        .as_array()
        .map(|a| a.iter().filter_map(|a| a["name"].as_str()).collect())
        .unwrap_or_default();
    let suffix = target.suffix();
    let archive = assets
        .iter()
        .find(|n| n.ends_with(&suffix))
        .map(|n| (*n).to_owned());
    let sha256 = archive
        .as_ref()
        .map(|name| format!("{name}.sha256"))
        .filter(|name| assets.contains(&name.as_str()));
    let manifest_name = target.manifest();
    Ok(Release {
        name: json["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(&tag)
            .to_owned(),
        notes: json["body"].as_str().unwrap_or_default().trim().to_owned(),
        url: json["html_url"].as_str().unwrap_or_default().to_owned(),
        tag,
        archive,
        sha256,
        manifest: assets
            .iter()
            .find(|n| **n == manifest_name)
            .map(|n| (*n).to_owned()),
        urls: json["assets"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|a| {
                        Some((
                            a["name"].as_str()?.to_owned(),
                            a["browser_download_url"].as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// La dernière publication, ou `None` s'il n'y en a pas (ou si le dépôt privé n'est pas accessible sans `gh auth login`).
/// Passe par `gh` (le jeton de l'utilisateur, qui ouvre les dépôts privés), sinon par une requête anonyme. La variable
/// `RSDEV_UPDATE_FILE` désigne un fichier JSON qui tient lieu de réponse (essais).
pub fn latest() -> Result<Option<Release>, String> {
    if let Some(file) = std::env::var_os("RSDEV_UPDATE_FILE") {
        let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
        let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        return parse_release(&json).map(Some);
    }
    let slug = slug(REPOSITORY).ok_or("dépôt des publications inconnu")?;
    let path = format!("repos/{slug}/releases/latest");
    match crate::platform::command("gh")
        .args(["api", &path])
        .stdin(Stdio::null())
        .env("GH_PROMPT_DISABLED", "1")
        .output()
    {
        Ok(out) if out.status.success() => {
            let json: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
            parse_release(&json).map(Some)
        }
        Ok(out) => {
            let error = String::from_utf8_lossy(&[out.stderr, out.stdout].concat()).into_owned();
            if error.contains("404") || error.contains("Not Found") {
                Ok(None)
            } else {
                Err(error
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("échec de gh")
                    .trim()
                    .to_owned())
            }
        }
        Err(_) => anonymous(&path),
    }
}

fn anonymous(path: &str) -> Result<Option<Release>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("Kiln-update")
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .get(format!("https://api.github.com/{path}"))
        .header("accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("GitHub injoignable : {e}"))?;
    match response.status().as_u16() {
        404 => Ok(None),
        200 => {
            let text = response
                .body_mut()
                .read_to_string()
                .map_err(|e| e.to_string())?;
            let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            parse_release(&json).map(Some)
        }
        status => Err(format!("GitHub a répondu {status}")),
    }
}

/// Vérifie qu'un fichier a l'empreinte SHA-256 que dit son fichier `.sha256` (`empreinte  nom`).
pub fn verify(file: &Path, sha_file: &Path) -> Result<(), String> {
    let expected = std::fs::read_to_string(sha_file)
        .map_err(|e| e.to_string())?
        .split_whitespace()
        .next()
        .map(str::to_ascii_lowercase)
        .ok_or("fichier d'empreinte vide")?;
    let mut hasher = Sha256::new();
    let mut input = std::fs::File::open(file).map_err(|e| e.to_string())?;
    std::io::copy(&mut input, &mut hasher).map_err(|e| e.to_string())?;
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "l'empreinte ne correspond pas (attendue {expected}, reçue {actual})"
        ))
    }
}

/// Un fichier prêt : téléchargé et vérifié.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub file: PathBuf,
    pub version: String,
    pub sha256: String,
    /// Vrai si un manifeste signé par la clé de l'application le garantit.
    pub signed: bool,
}

/// Le manifeste signé d'une publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

pub const MANIFEST: &str = "kiln-manifest.json";
/// Ce qui est signé commence par ce domaine : une signature ne vaut que pour un manifeste de Kiln.
pub const DOMAIN: &[u8] = b"kiln-mise-a-jour-v1\n";
/// La clé publique des mises à jour ; vide tant qu'elle n'a pas été créée (`kiln-release generate`).
pub const PUBLIC_KEY: &str = include_str!("../assets/update-key.pub");

/// Le manifeste d'une version, signé : `{"contenu": "…", "signature": "…"}`.
pub fn sign_manifest(
    key: &ring::signature::Ed25519KeyPair,
    version: &str,
    file: &str,
    size: u64,
    sha256: &str,
) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let content = serde_json::json!({
        "version": version, "fichier": file, "taille": size, "sha256": sha256
    })
    .to_string();
    let signature = key.sign(&[DOMAIN, content.as_bytes()].concat());
    serde_json::json!({"contenu": content, "signature": STANDARD.encode(signature.as_ref())})
        .to_string()
}

/// Rien n'est cru avant la signature ; la version doit être plus récente que `current`.
pub fn verify_manifest(text: &str, public_key: &str, current: &str) -> Result<Manifest, String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let refused = "La mise à jour proposée n'est pas signée par la clé de Kiln : elle est refusée.";
    let envelope: Value = serde_json::from_str(text).map_err(|_| "Manifeste illisible")?;
    let content = envelope["contenu"].as_str().ok_or("Manifeste illisible")?;
    let signature = envelope["signature"]
        .as_str()
        .and_then(|s| STANDARD.decode(s).ok())
        .ok_or(refused)?;
    let key = STANDARD
        .decode(public_key.trim())
        .map_err(|_| "Clé de mise à jour illisible")?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&[DOMAIN, content.as_bytes()].concat(), &signature)
        .map_err(|_| refused)?;
    let json: Value = serde_json::from_str(content).map_err(|_| "Manifeste illisible")?;
    let manifest = Manifest {
        version: json["version"]
            .as_str()
            .ok_or("Manifeste sans version")?
            .to_owned(),
        file: json["fichier"]
            .as_str()
            .ok_or("Manifeste sans fichier")?
            .to_owned(),
        size: json["taille"].as_u64().ok_or("Manifeste sans taille")?,
        sha256: json["sha256"]
            .as_str()
            .ok_or("Manifeste sans empreinte")?
            .to_ascii_lowercase(),
    };
    if !safe_name(&manifest.file) || !safe_name(&manifest.version) {
        return Err("Manifeste refusé : nom de fichier ou version inattendus".into());
    }
    if !is_newer(&manifest.version, current) {
        return Err(format!(
            "La version {} n'est pas plus récente que celle-ci",
            manifest.version
        ));
    }
    Ok(manifest)
}

/// Ce qui peut aller dans un chemin ou sur une ligne de commande sans surprise.
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c))
}

/// Un dossier temporaire neuf, à la personne seule.
pub fn private_dir(prefix: &str) -> Result<PathBuf, String> {
    let dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .map_err(|e| e.to_string())?
        .keep();
    Ok(dir)
}

fn digest(file: &Path) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut input = std::fs::File::open(file).map_err(|e| e.to_string())?;
    std::io::copy(&mut input, &mut hasher).map_err(|e| e.to_string())?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Télécharge `name` de la publication dans `dir` : par `gh` (dépôt privé), sinon par son adresse publique.
fn fetch(release: &Release, name: &str, dir: &Path) -> Result<PathBuf, String> {
    let target = dir.join(name);
    if !safe_name(name) {
        return Err(format!("Nom de fichier refusé : {name}"));
    }
    let slug = slug(REPOSITORY).ok_or("dépôt des publications inconnu")?;
    let by_gh = crate::lsp::find_program("gh").map(|gh| {
        crate::platform::command(gh)
            .args([
                "release",
                "download",
                &release.tag,
                "--repo",
                slug,
                "--clobber",
            ])
            .args(["--pattern", name, "--dir"])
            .arg(dir)
            .stdin(Stdio::null())
            .env("GH_PROMPT_DISABLED", "1")
            .output()
    });
    if let Some(Ok(output)) = &by_gh
        && output.status.success()
        && target.is_file()
    {
        return Ok(target);
    }
    let url = release
        .urls
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, url)| url)
        .filter(|url| url.starts_with("https://github.com/"))
        .ok_or("téléchargement impossible : « gh auth login » donne accès au dépôt privé")?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(900)))
        .user_agent("Kiln-update")
        .build()
        .into();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|e| format!("Téléchargement interrompu : {e}"))?;
    let mut file = std::fs::File::create(&target).map_err(|e| e.to_string())?;
    let mut reader = std::io::Read::take(response.body_mut().as_reader(), 1 << 30);
    std::io::copy(&mut reader, &mut file)
        .map_err(|e| format!("Téléchargement interrompu : {e}"))?;
    Ok(target)
}

/// Télécharge l'archive d'une publication dans `dir` et la vérifie : contre le manifeste signé si l'application a une
/// clé, sinon contre son empreinte. L'archive refusée est supprimée.
pub fn download(release: &Release, dir: &Path) -> Result<Package, String> {
    let archive = release
        .archive
        .as_deref()
        .ok_or("la publication n'a rien pour ce système")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let expected = if PUBLIC_KEY.trim().is_empty() {
        None
    } else {
        let name = release
            .manifest
            .as_deref()
            .ok_or("la publication n'a pas de manifeste signé")?;
        let text =
            std::fs::read_to_string(fetch(release, name, dir)?).map_err(|e| e.to_string())?;
        let manifest = verify_manifest(&text, PUBLIC_KEY, CURRENT)?;
        if manifest.file != archive {
            return Err("le manifeste signé désigne une autre archive".into());
        }
        Some(manifest)
    };
    let path = fetch(release, archive, dir)?;
    let checked = match &expected {
        Some(manifest) => {
            let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
            if size != manifest.size || digest(&path)? != manifest.sha256 {
                Err("l'archive ne correspond pas au manifeste signé".to_owned())
            } else {
                Ok(())
            }
        }
        None => {
            let sha = release
                .sha256
                .as_deref()
                .ok_or("la publication n'a pas d'empreinte")?;
            verify(&path, &fetch(release, sha, dir)?)
        }
    };
    if let Err(error) = checked {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    Ok(Package {
        sha256: digest(&path)?,
        version: expected.as_ref().map_or_else(
            || release.tag.trim_start_matches('v').to_owned(),
            |m| m.version.clone(),
        ),
        signed: expected.is_some(),
        file: path,
    })
}

/// Ce que la mise à jour remplacerait : `Kiln.app` sur Mac, le dossier d'installation ailleurs. `None` pour un Kiln
/// lancé depuis le dossier de compilation ou depuis l'archive portable.
pub fn current_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    installed_at(&exe, Target::current())
}

fn installed_at(exe: &Path, target: Target) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let found = match target {
        Target::Mac => {
            let app = dir.parent()?.parent()?;
            (app.extension().is_some_and(|e| e == "app") && dir.ends_with("Contents/MacOS"))
                .then(|| app.to_path_buf())?
        }
        // La marque n'est posée que par notre `.msi` : l'archive portable n'est pas une installation.
        Target::Windows => dir.join(FORMAT_MARK).is_file().then(|| dir.into())?,
        Target::Deb(_) | Target::Rpm(_) => dir.ends_with("usr/lib/kiln").then(|| dir.into())?,
    };
    Some(found)
}

/// L'équipe Apple qui a signé `app` ; `None` pour une signature « ad hoc ».
pub fn signing_team(app: &Path) -> Option<String> {
    let output = crate::platform::command("/usr/bin/codesign")
        .args(["-d", "--verbose=2"])
        .arg(app)
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .filter(|team| *team != "not set")
        .map(str::to_owned)
}

/// Ce paquet peut-il remplacer `app` tout seul ? Sinon, pourquoi.
pub fn installable(package: &Package, app: &Path) -> Result<(), String> {
    match Target::current() {
        Target::Mac => {
            if !package.signed && signing_team(app).is_none() {
                return Err(
                    "ni clé de mise à jour ni certificat Apple : installez l'archive à la main"
                        .into(),
                );
            }
            let parent = app.parent().ok_or("application sans dossier")?;
            if parent.starts_with("/Volumes") || tempfile::tempfile_in(parent).is_err() {
                return Err(format!(
                    "Kiln ne peut pas se remplacer dans {} : glissez-le d'abord dans Applications",
                    parent.display()
                ));
            }
        }
        Target::Deb(_) => {
            return Err(format!(
                "installez-le avec : sudo apt install {}",
                package.file.display()
            ));
        }
        Target::Rpm(_) => {
            return Err(format!(
                "installez-le avec : sudo dnf install {}",
                package.file.display()
            ));
        }
        Target::Windows if !package.signed => {
            return Err("sans manifeste signé : installez le fichier à la main".into());
        }
        Target::Windows => {}
    }
    Ok(())
}

/// Lance l'aide qui remplacera `app` dès que ce processus sera fermé : l'appelant doit alors quitter.
pub fn install(package: &Package, app: &Path) -> Result<(), String> {
    installable(package, app)?;
    let target = Target::current();
    let (script, name) = match target {
        Target::Mac => (include_str!("../assets/update-mac.sh"), "update-mac.sh"),
        Target::Windows => (
            include_str!("../assets/update-windows.ps1"),
            "update-windows.ps1",
        ),
        // Sous Linux, `installable` a déjà refusé : c'est à l'administrateur de poser le paquet.
        Target::Deb(_) | Target::Rpm(_) => return installable(package, app),
    };
    let dir = private_dir("kiln-maj")?;
    // Une copie à la personne seule, revérifiée : personne ne la remplace entre la vérification et l'installation.
    let copy = dir.join(
        package
            .file
            .file_name()
            .ok_or("fichier de mise à jour sans nom")?,
    );
    std::fs::copy(&package.file, &copy).map_err(|e| e.to_string())?;
    if digest(&copy)? != package.sha256 {
        return Err("Le fichier a changé depuis sa vérification : rien n'est installé".into());
    }
    let helper = dir.join(name);
    // BOM : sans lui, Windows PowerShell 5 lit les accents de travers.
    let script = if target == Target::Windows {
        format!("\u{feff}{script}")
    } else {
        script.to_owned()
    };
    std::fs::write(&helper, script).map_err(|e| e.to_string())?;
    let log = std::fs::File::create(package.file.with_file_name("installation.log"))
        .map_err(|e| e.to_string())?;
    let mut command = if target == Target::Windows {
        let mut command = crate::platform::command("powershell.exe");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "RemoteSigned",
            "-File",
        ]);
        command
    } else {
        crate::platform::command("/bin/sh")
    };
    command
        .arg(&helper)
        .arg(std::process::id().to_string())
        .arg(&copy)
        .arg(app)
        .arg(&package.sha256)
        .arg(&package.version)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    // Son propre groupe de processus : elle survit à la fermeture de Kiln.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command
        .spawn()
        .map_err(|e| format!("L'installation n'a pas pu démarrer : {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(target_os = "macos")]
    use std::process::Command;

    #[test]
    fn versions_compare_by_number_and_prereleases_come_first() {
        assert!(
            is_newer("v0.2.0", "0.1.0")
                && is_newer("1.0.0", "0.9.9")
                && is_newer("v0.1.10", "0.1.9")
        );
        assert!(!is_newer("v0.1.0", "0.1.0") && !is_newer("0.0.9", "0.1.0"));
        assert!(
            is_newer("1.0.0", "1.0.0-rc.1"),
            "la version finale suit sa préversion"
        );
        assert!(!is_newer("1.0.0-rc.1", "1.0.0"));
        assert!(is_newer("1.2", "1.1.9"), "un nombre manquant vaut zéro");
        assert!(!is_newer("n'importe quoi", "0.1.0") && !is_newer("1.2.3.4", "0.1.0"));
        assert_eq!(parse_version("v1.2.3+build5"), Some(([1, 2, 3], false)));
        assert!(
            parse_version(CURRENT).is_some(),
            "la version du paquet doit se lire"
        );
    }

    #[test]
    fn the_repository_slug_is_read_from_its_url() {
        assert_eq!(
            slug("https://github.com/Masmarino/kiln"),
            Some("Masmarino/kiln")
        );
        assert_eq!(slug("https://github.com/a/b.git/"), Some("a/b"));
        assert_eq!(slug("https://exemple.org/a/b"), None);
        assert_eq!(slug("https://github.com/seul"), None);
        assert!(slug(REPOSITORY).is_some());
    }

    #[test]
    fn a_github_release_is_read_with_its_macos_assets() {
        let json = json!({
            "tag_name": "v0.2.0", "name": "", "body": "  Nouveautés\n- tout  ", "html_url": "https://github.com/x/y/releases/tag/v0.2.0",
            "assets": [{"name": "Kiln-v0.2.0-macos-arm64.zip"}, {"name": "Kiln-v0.2.0-macos-arm64.zip.sha256"}, {"name": "autre.txt"}]
        });
        let release = parse_release_for(&json, Target::Mac).unwrap();
        assert_eq!(release.name, "v0.2.0");
        assert_eq!(release.notes, "Nouveautés\n- tout");
        assert_eq!(
            release.archive.as_deref(),
            Some("Kiln-v0.2.0-macos-arm64.zip")
        );
        assert_eq!(
            release.sha256.as_deref(),
            Some("Kiln-v0.2.0-macos-arm64.zip.sha256")
        );
        assert!(release.newer_than_current());
        assert!(parse_release(&json!({"message": "Not Found"})).is_err());
        assert_eq!(
            parse_release(&json!({"tag_name": "v0.0.1"}))
                .unwrap()
                .archive,
            None
        );
    }

    #[test]
    fn each_system_picks_its_own_file_checksum_and_manifest() {
        let names = [
            "Kiln-v9.0.0-macos-arm64.zip",
            "kiln-manifest.json",
            "Kiln-9.0.0-windows-x64.msi",
            "Kiln-9.0.0-windows-x64.msi.sha256",
            "kiln-manifest-windows-x64.json",
            "kiln-9.0.0-1.x86_64.rpm",
            "kiln-9.0.0-1.x86_64.rpm.sha256",
            "kiln-manifest-rpm-x86_64.json",
            "kiln_9.0.0_amd64.deb",
            "kiln-manifest-deb-amd64.json",
        ];
        let json = json!({"tag_name": "v9.0.0",
            "assets": names.map(|n| json!({"name": n}))});
        for (target, file, checksum) in [
            (Target::Mac, names[0], false),
            (Target::Windows, names[2], true),
            (Target::Rpm("x86_64"), names[5], true),
            (Target::Deb("amd64"), names[8], false),
        ] {
            let release = parse_release_for(&json, target).unwrap();
            assert_eq!(release.archive.as_deref(), Some(file));
            assert_eq!(release.manifest, Some(target.manifest()));
            assert_eq!(release.sha256.is_some(), checksum, "{target:?}");
        }
        let none = parse_release_for(&json, Target::Deb("arm64")).unwrap();
        assert_eq!((none.archive, none.manifest), (None, None));
    }

    #[test]
    fn only_a_real_installation_is_replaced() {
        let linux = |exe: &str, t| installed_at(Path::new(exe), t);
        assert_eq!(
            linux("/usr/lib/kiln/rsdev", Target::Deb("amd64")),
            Some("/usr/lib/kiln".into())
        );
        assert_eq!(
            linux("/usr/lib/kiln/rsdev", Target::Rpm("x86_64")),
            Some("/usr/lib/kiln".into())
        );
        assert_eq!(
            linux("/src/target/release/rsdev", Target::Deb("amd64")),
            None
        );
        assert_eq!(
            linux("/Applications/Kiln.app/Contents/MacOS/rsdev", Target::Mac),
            Some("/Applications/Kiln.app".into())
        );
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("rsdev.exe");
        assert_eq!(installed_at(&exe, Target::Windows), None);
        std::fs::write(dir.path().join("PAQUET"), "msi").unwrap();
        assert_eq!(installed_at(&exe, Target::Windows), Some(dir.path().into()));
    }

    #[test]
    fn a_download_is_accepted_only_with_the_right_checksum() {
        let dir = std::env::temp_dir().join(format!("kiln-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (zip, sha) = (dir.join("a.zip"), dir.join("a.zip.sha256"));
        std::fs::write(&zip, b"abc").unwrap();
        // SHA-256 de « abc » (vecteur du FIPS 180-2).
        let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        std::fs::write(&sha, format!("{}  a.zip\n", good.to_uppercase())).unwrap();
        assert_eq!(verify(&zip, &sha), Ok(()));
        std::fs::write(&sha, format!("{}  a.zip\n", good.replace('b', "c"))).unwrap();
        assert!(
            verify(&zip, &sha)
                .unwrap_err()
                .contains("ne correspond pas")
        );
        std::fs::write(&sha, "").unwrap();
        assert!(verify(&zip, &sha).is_err());
    }

    #[test]
    fn only_a_manifest_signed_by_our_key_is_believed() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use ring::signature::{Ed25519KeyPair, KeyPair as _};
        let new_key = || {
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
            Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
        };
        let (key, other) = (new_key(), new_key());
        let public = STANDARD.encode(key.public_key().as_ref());
        let manifest = sign_manifest(&key, "9.0.0", "Kiln.zip", 3, "AB");
        let read = verify_manifest(&manifest, &public, "0.1.0").unwrap();
        assert_eq!(
            (read.file.as_str(), read.size, read.sha256.as_str()),
            ("Kiln.zip", 3, "ab")
        );
        let forged = sign_manifest(&other, "9.0.0", "Kiln.zip", 3, "ab");
        assert!(
            verify_manifest(&forged, &public, "0.1.0")
                .unwrap_err()
                .contains("refusée")
        );
        let altered = manifest.replace("9.0.0", "9.0.1");
        assert!(verify_manifest(&altered, &public, "0.1.0").is_err());
        // Pas de retour en arrière, même signé.
        assert!(verify_manifest(&manifest, &public, "9.0.0").is_err());
        let escape = sign_manifest(&key, "9.0.0", "../Kiln.zip", 3, "ab");
        assert!(verify_manifest(&escape, &public, "0.1.0").is_err());
    }

    /// Un faux Kiln.app signé « ad hoc », dont l'exécutable est un script qui reste ouvert un moment.
    #[cfg(target_os = "macos")]
    fn fake_app(dir: &Path, version: &str, alive: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let app = dir.join("Kiln.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>test.kiln</string><key>CFBundleExecutable</key><string>rsdev</string><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
            ),
        )
        .unwrap();
        let exe = app.join("Contents/MacOS/rsdev");
        let body = if alive {
            "#!/bin/sh\nsleep 5\n"
        } else {
            "#!/bin/sh\nexit 0\n"
        };
        std::fs::write(&exe, body).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let signed = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .output()
            .unwrap();
        assert!(signed.status.success());
        app
    }

    /// L'aide d'installation, jouée pour de vrai sur de faux paquets : elle pose la nouvelle version, et revient à
    /// l'ancienne quand la nouvelle ne démarre pas ou n'est pas celle annoncée.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_helper_swaps_the_application_and_rolls_back() {
        use std::os::unix::fs::PermissionsExt;
        let run = |starts: bool, announced: &str| {
            let dir = tempfile::tempdir().unwrap();
            let installed = fake_app(&dir.path().join("Applications"), "1.0.0", true);
            let next = fake_app(&dir.path().join("build"), "2.0.0", starts);
            let zip = dir.path().join("work/Kiln.zip");
            std::fs::create_dir_all(zip.parent().unwrap()).unwrap();
            let packed = Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(&next)
                .arg(&zip)
                .status()
                .unwrap();
            assert!(packed.success());
            // « Ouvrir » : lancer l'exécutable sans attendre.
            let open = dir.path().join("open");
            std::fs::write(
                &open,
                "#!/bin/sh\n\"$1/Contents/MacOS/rsdev\" >/dev/null 2>&1 &\n",
            )
            .unwrap();
            std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
            let output = Command::new("/bin/sh")
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/update-mac.sh"))
                .arg("999999")
                .arg(&zip)
                .arg(&installed)
                .arg(digest(&zip).unwrap())
                .arg(announced)
                .arg(&open)
                .arg("2")
                .output()
                .unwrap();
            let plist = std::fs::read_to_string(installed.join("Contents/Info.plist")).unwrap();
            (
                output.status.success(),
                plist.contains("2.0.0"),
                String::from_utf8_lossy(&output.stdout).into_owned(),
            )
        };
        let (ok, replaced, log) = run(true, "2.0.0");
        assert!(ok && replaced, "{log}");
        let (ok, replaced, log) = run(false, "2.0.0");
        assert!(
            !ok && !replaced && log.contains("l'ancienne revient"),
            "{log}"
        );
        let (ok, replaced, log) = run(true, "3.0.0");
        assert!(!ok && !replaced && log.contains("refusée"), "{log}");
    }

    #[test]
    fn a_release_json_file_stands_in_for_the_network_when_asked() {
        let dir = std::env::temp_dir().join(format!("kiln-update-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("release.json");
        std::fs::write(
            &file,
            r#"{"tag_name": "v9.0.0", "html_url": "https://x", "body": "b"}"#,
        )
        .unwrap();
        // SAFETY: variable propre à ce test ; aucun autre test ne l'utilise.
        unsafe { std::env::set_var("RSDEV_UPDATE_FILE", &file) };
        let release = latest().unwrap().unwrap();
        // SAFETY: même variable, propre à ce test.
        unsafe { std::env::remove_var("RSDEV_UPDATE_FILE") };
        assert_eq!(release.tag, "v9.0.0");
        assert!(release.newer_than_current());
    }
}
