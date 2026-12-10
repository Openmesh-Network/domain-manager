mod api;
mod auth;
mod settings;
mod db;
mod dns;
mod error;

use std::path::{Path, PathBuf};

use actix_web::{App, HttpServer, web};
use clap::{Parser, Subcommand};

use crate::{
    api::Domains,
    settings::Settings,
    db::Db,
    error::{AppError, AppResult},
};

#[derive(Parser)]
#[command(
    name = "domain-manager",
    version,
    about = "Manage DNS records for (sub)domains"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the HTTP API on the configured Unix socket.
    Serve,
    /// Apply embedded sqlx migrations.
    Migrate,
    /// Import legacy db.<subdomain>.<domain> zone files. Run once per base
    /// domain when serving multiple domains.
    ImportZones {
        #[arg(long)]
        domain: String,
        #[arg(long)]
        dir: PathBuf,
    },
}

#[actix_web::main]
async fn main() {
    env_logger::init();

    if let Err(error) = run().await {
        log::error!("{error}");
        std::process::exit(1);
    }
}

async fn run() -> AppResult<()> {
    let cli = Cli::parse();

    match cli.command.unwrap_or(Command::Serve) {
        Command::Migrate => {
            let config = Settings::from_env()?;
            Db::migrate(&config.database_url).await?;
            log::info!("Database migrations applied");
        }
        Command::ImportZones { domain, dir } => {
            let config = Settings::from_env()?;
            Db::migrate(&config.database_url).await?;

            let domain = dns::normalize_domain(&domain)?;
            let db = Db::connect(&config.database_url).await?;
            import_zones(&db, &domain, &dir).await?;
        }
        Command::Serve => {
            let config = Settings::from_env()?;
            let domains = config
                .domains()
                .iter()
                .map(|domain| dns::normalize_domain(domain))
                .collect::<AppResult<Vec<_>>>()?;
            let db = web::Data::new(Db::connect(&config.database_url).await?);
            let domains = web::Data::new(Domains::new(domains));

            HttpServer::new(move || {
                App::new()
                    .app_data(db.clone())
                    .app_data(domains.clone())
                    .configure(api::configure)
            })
            .bind_uds(&config.socket)?
            .run()
            .await?;
        }
    }

    Ok(())
}

async fn import_zones(db: &Db, domain: &str, dir: &Path) -> AppResult<()> {
    let entries = std::fs::read_dir(dir).map_err(|error| {
        AppError::BadRequest(format!("Could not read {}: {error}", dir.display()))
    })?;
    let suffix = format!(".{domain}");
    let mut imported = 0;

    for entry in entries {
        let entry = entry?;
        if !entry.path().is_file() {
            continue;
        }

        let file_name = entry.file_name().to_string_lossy().to_string();
        if !file_name.starts_with("db.") || !file_name.ends_with(&suffix) {
            continue;
        }

        let contents = std::fs::read_to_string(entry.path())?;
        let Some(import) = dns::parse_zone_file(&file_name, domain, &contents)? else {
            continue;
        };

        db.import_zone(domain, &import).await?;
        log::info!(
            "Imported {} into {}",
            entry.path().display(),
            import.subdomain
        );
        imported += 1;
    }

    log::info!("Imported {imported} legacy zone files");
    Ok(())
}
