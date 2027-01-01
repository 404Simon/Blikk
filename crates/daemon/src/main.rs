mod cache;
mod confine;
mod drives;
mod hub;
mod keeper;
mod pool;
mod server;
mod volumes;
mod worker;

use std::env;
use std::error::Error;
use std::process::ExitCode;
use std::sync::Arc;

use blikk_core::paths::Paths;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::FmtSpan;

use drives::Drives;
use hub::Hub;
use pool::Pool;
use server::Server;

const USAGE: &str = "usage: blikk daemon";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("BLIKK_LOG").unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_span_events(FmtSpan::CLOSE)
        .with_writer(std::io::stderr)
        .init();
    let result = match env::args().nth(1).as_deref() {
        Some("daemon") => serve(),
        Some(worker::COMMAND) => worker::run().map_err(Into::into),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn serve() -> Result<(), Box<dyn Error>> {
    let paths = Paths::find()?;
    let server = Server::bind(&paths)?;
    confine::to_own_folders(&paths)?;
    let drives = Drives::connect()
        .inspect_err(|error| tracing::warn!("new drives go unnoticed: {error}"))
        .ok();
    let pool = Pool::start(&paths.cache)?;
    let hub = Arc::new(Hub::open(paths, pool, drives)?);
    cache::tidy(&hub);
    volumes::watch(&hub)?;
    Hub::keep_libraries(&hub)?;
    drives::watch(&hub);
    server.run(&hub)?;
    Ok(())
}
