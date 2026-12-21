//! `kiln-audit` : l'audit de sécurité de Kiln en ligne de commande, pour la CI.

use std::process::ExitCode;

use rsdev_core::security::cli;

fn main() -> ExitCode {
    let options = match cli::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("kiln-audit : {error}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    if options.help {
        print!("{}", cli::USAGE);
        return ExitCode::SUCCESS;
    }
    match cli::run(&options) {
        Ok(outcome) => {
            match &options.output {
                Some(file) => {
                    if let Err(error) = std::fs::write(file, &outcome.text) {
                        eprintln!(
                            "kiln-audit : impossible d'écrire {} : {error}",
                            file.display()
                        );
                        return ExitCode::from(2);
                    }
                }
                None => print!("{}", outcome.text),
            }
            eprintln!("kiln-audit : {}", outcome.summary);
            ExitCode::from(outcome.code as u8)
        }
        Err(error) => {
            eprintln!("kiln-audit : {error}");
            ExitCode::from(2)
        }
    }
}
