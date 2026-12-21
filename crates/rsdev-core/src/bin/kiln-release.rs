//! L'outil de publication : la clé qui signe les mises à jour, et le manifeste d'une archive. La clé privée reste sur
//! la machine qui publie (trousseau de session, ou fichier désigné par `KILN_UPDATE_KEY_FILE`) ; elle ne va jamais dans
//! le dépôt.
//!
//!   kiln-release generate            crée la paire et inscrit la clé publique dans le code
//!   kiln-release sign <zip> <version> <manifeste>
//!   kiln-release check <manifeste>   revérifie comme le fera l'application

use std::{path::Path, process::Command};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use rsdev_core::update;
use sha2::{Digest as _, Sha256};

const SERVICE: &str = "kiln-mise-a-jour";
const PUBLIC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/update-key.pub");

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["generate"] => generate(),
        ["sign", zip, version, out] => sign(Path::new(zip), version, Path::new(out)),
        ["check", manifest] => check(Path::new(manifest)),
        _ => Err(
            "usage : kiln-release generate | sign <zip> <version> <manifeste> | check <manifeste>"
                .into(),
        ),
    };
    if let Err(error) = done {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn key_file() -> Option<std::path::PathBuf> {
    std::env::var_os("KILN_UPDATE_KEY_FILE").map(Into::into)
}

fn stored() -> Result<Option<String>, String> {
    if let Some(file) = key_file() {
        return Ok(std::fs::read_to_string(file).ok());
    }
    let output = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            SERVICE,
            "-a",
            "cle-privee",
            "-w",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    Ok(output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned()))
}

fn pair() -> Result<Ed25519KeyPair, String> {
    let text = stored()?.ok_or("aucune clé : lancez d'abord « kiln-release generate »")?;
    let bytes = STANDARD.decode(text.trim()).map_err(|e| e.to_string())?;
    Ed25519KeyPair::from_pkcs8(&bytes).map_err(|e| e.to_string())
}

/// Une clé existante n'est jamais remplacée : les applications installées ne font confiance qu'à elle.
fn generate() -> Result<(), String> {
    if stored()?.is_some() {
        return Err("une clé existe déjà ; la remplacer couperait les mises à jour des applications installées".into());
    }
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
        .map_err(|_| "génération impossible")?;
    let private = STANDARD.encode(pkcs8.as_ref());
    if let Some(file) = key_file() {
        use std::io::Write as _;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&file)
            .and_then(|mut f| f.write_all(private.as_bytes()))
            .map_err(|e| format!("{} : {e}", file.display()))?;
    } else {
        // « -T "" » : aucune application n'est de confiance, chaque lecture demande votre accord.
        let status = Command::new("/usr/bin/security")
            .args([
                "add-generic-password",
                "-s",
                SERVICE,
                "-a",
                "cle-privee",
                "-T",
                "",
                "-w",
                &private,
            ])
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("le trousseau a refusé la clé".into());
        }
    }
    let public = STANDARD.encode(pair()?.public_key().as_ref());
    std::fs::write(PUBLIC, format!("{public}\n")).map_err(|e| e.to_string())?;
    println!(
        "Clé publique inscrite dans assets/update-key.pub : {public}\nÀ valider par un commit. Sauvegardez la clé privée."
    );
    Ok(())
}

fn sign(zip: &Path, version: &str, out: &Path) -> Result<(), String> {
    let data = std::fs::read(zip).map_err(|e| format!("{} : {e}", zip.display()))?;
    let digest: String = Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let name = zip
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("nom d'archive illisible")?;
    let manifest = update::sign_manifest(&pair()?, version, name, data.len() as u64, &digest);
    std::fs::write(out, manifest).map_err(|e| e.to_string())?;
    check(out)
}

fn check(manifest: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(manifest).map_err(|e| e.to_string())?;
    let public = std::fs::read_to_string(PUBLIC).map_err(|e| e.to_string())?;
    let read = update::verify_manifest(&text, &public, "0.0.0")?;
    println!(
        "Bon : {} {} ({} octets)",
        read.version, read.file, read.size
    );
    Ok(())
}
