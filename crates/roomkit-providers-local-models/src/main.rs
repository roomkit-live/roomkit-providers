//! `roomkit-local-models`: list, download and locate local models.
#![forbid(unsafe_code)]
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the program answers on its output"
)]

use roomkit_providers_local_models::{
    LocalModelError, default_models_dir, download_local_model, find_local_model, is_downloaded,
    list_local_models, local_model_dir,
};
use std::{env, error::Error, path::PathBuf, process::ExitCode};

const USAGE: &str = "usage: roomkit-local-models list [--kind KIND] [--models-dir DIR]
       roomkit-local-models download [--models-dir DIR] NAME...
       roomkit-local-models path [--models-dir DIR] NAME...";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args().skip(1);
    let command = arguments.next().ok_or(USAGE)?;
    let (mut names, mut kind, mut models_dir) = (Vec::new(), None, None);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--kind" if command == "list" => kind = Some(arguments.next().ok_or(USAGE)?),
            "--models-dir" => models_dir = Some(PathBuf::from(arguments.next().ok_or(USAGE)?)),
            option if option.starts_with('-') => return Err(USAGE.into()),
            _ => names.push(argument),
        }
    }
    let directory = models_dir.map_or_else(default_models_dir, Ok)?;
    // Every name is checked before the first download.
    let models = names.iter().map(|name| find_local_model(name, None));
    let models = models.collect::<Result<Vec<_>, LocalModelError>>()?;
    match command.as_str() {
        "list" if models.is_empty() => {
            for model in list_local_models(kind.as_deref())? {
                let here = is_downloaded(model, Some(&directory))?;
                println!(
                    "{} {:<44} {:<20} {:>5} MB  {}",
                    if here { '*' } else { ' ' },
                    model.name,
                    model.kind,
                    model.size_mb,
                    model.description
                );
            }
            println!("\n* downloaded in {}", directory.display());
        }
        "download" if !models.is_empty() => {
            for model in models {
                if !is_downloaded(model, Some(&directory))? {
                    println!("Downloading {} ({} MB)", model.name, model.size_mb);
                }
                let path = download_local_model(model, Some(&directory)).await?;
                println!("{}", path.display());
            }
        }
        "path" if !models.is_empty() => {
            for model in models {
                println!("{}", local_model_dir(model, Some(&directory))?.display());
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
