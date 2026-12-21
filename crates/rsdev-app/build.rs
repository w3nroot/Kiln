//! Sous Windows, met l'icône de Kiln dans l'exécutable : gpui charge la ressource n° 1.

fn main() {
    println!("cargo:rerun-if-changed=kiln.rc");
    println!("cargo:rerun-if-changed=../../assets/Kiln.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        // Sans compilateur de ressources (compilation croisée depuis le Mac), on se passe de l'icône.
        embed_resource::compile("kiln.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("kiln.rc");
    }
}
