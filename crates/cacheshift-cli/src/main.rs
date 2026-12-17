use cacheshift_core::{scan, Game, Inventory, Library};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::{path::PathBuf, process::ExitCode};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Parser)]
#[command(
    name = "cacheshift",
    version,
    about = "Read-only Linux Steam storage diagnostics (M1 preview)"
)]
struct Cli {
    #[arg(long, global = true)]
    steam_root: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "text", global = true)]
    format: Format,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Scan,
    Libraries {
        #[command(subcommand)]
        command: ListCommand,
    },
    Games {
        #[command(subcommand)]
        command: ListCommand,
    },
    Analyze {
        app_id: u32,
        #[arg(long)]
        library: Option<PathBuf>,
    },
    Doctor,
}

#[derive(Subcommand)]
enum ListCommand {
    List,
}

fn json<T: Serialize + ?Sized>(value: &T) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn mount_text(mount: Option<&cacheshift_core::Mount>) -> String {
    match mount {
        Some(m) => format!(
            "{} · {} · {}",
            m.source,
            m.filesystem,
            match m.rotational {
                Some(true) => "HDD",
                Some(false) => "non-rotational",
                None => "media unknown",
            }
        ),
        None => "mount unknown".into(),
    }
}

fn library_text(library: &Library) {
    println!(
        "{:?}  {}  [{}]",
        library.availability,
        library.path.display(),
        mount_text(library.mount.as_ref())
    );
    if let Some(reason) = &library.reason {
        println!("  {reason}");
    }
}

fn game_text(game: &Game, detailed: bool) {
    let size = game
        .manifest_size_bytes
        .map_or("unknown size".to_owned(), |n| {
            format!("{:.2} GiB (manifest)", n as f64 / 1073741824.0)
        });
    println!(
        "{}  {}  ·  {}  ·  {}",
        game.app_id,
        game.name,
        size,
        game.library.display()
    );
    if detailed {
        println!(
            "  Install: {} (present={})",
            game.install_dir.display(),
            game.install_present
        );
        for (label, cache) in [
            ("Proton prefix", &game.prefix),
            ("Steam shader cache", &game.steam_shader_cache),
        ] {
            println!("  {label}: {} · {}", cache.state, cache.path.display());
            if let Some(target) = &cache.resolved_path {
                println!(
                    "    Resolved: {} [{}]",
                    target.display(),
                    mount_text(cache.mount.as_ref())
                );
            }
        }
        println!("  Private driver/pipeline caches and renderer not inspected yet.");
    }
}

fn scan_text(inventory: &Inventory, doctor: bool) {
    println!("Steam root: {}", inventory.steam_root.display());
    println!(
        "Libraries: {} | Manifest entries: {}",
        inventory.libraries.len(),
        inventory.games.len()
    );
    for library in &inventory.libraries {
        library_text(library);
    }
    println!("GPUs (PCI detection):");
    for gpu in &inventory.gpus {
        println!(
            "  {} {} {} · driver {}",
            gpu.pci_address,
            gpu.vendor,
            gpu.device_id,
            gpu.driver.as_deref().unwrap_or("unknown")
        );
    }
    if doctor {
        println!("\nObserved game locations:");
        for game in &inventory.games {
            game_text(game, true);
        }
        println!("\nNo migration, performance measurement, or cache-hit validation performed.");
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let inventory = scan(cli.steam_root.as_deref())?;
    let doctor = matches!(&cli.command, Command::Doctor);
    if matches!(cli.format, Format::Text)
        || !matches!(&cli.command, Command::Scan | Command::Doctor)
    {
        for warning in &inventory.warnings {
            eprintln!("Warning: {warning}");
        }
    }
    match cli.command {
        Command::Scan | Command::Doctor => {
            if matches!(cli.format, Format::Json) {
                json(&inventory)?;
            } else {
                scan_text(&inventory, doctor);
            }
        }
        Command::Libraries {
            command: ListCommand::List,
        } => {
            if matches!(cli.format, Format::Json) {
                json(&inventory.libraries)?;
            } else {
                for lib in &inventory.libraries {
                    library_text(lib);
                }
            }
        }
        Command::Games {
            command: ListCommand::List,
        } => {
            if matches!(cli.format, Format::Json) {
                json(&inventory.games)?;
            } else {
                for game in &inventory.games {
                    game_text(game, false);
                }
            }
        }
        Command::Analyze { app_id, library } => {
            let matches: Vec<_> = inventory
                .games
                .iter()
                .filter(|g| {
                    g.app_id == app_id
                        && (library.is_none() || library.as_ref() == Some(&g.library))
                })
                .collect();
            match matches.as_slice() {
                [] => return Err("AppID not found in scanned online libraries".into()),
                [game] => {
                    if matches!(cli.format, Format::Json) {
                        json(game)?;
                    } else {
                        game_text(game, true);
                    }
                }
                _ => {
                    return Err(
                        "AppID is ambiguous; specify exact --library PATH from inventory".into(),
                    )
                }
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::from(1)
        }
    }
}
