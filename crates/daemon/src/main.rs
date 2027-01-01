mod cache;
mod confine;
mod drives;
mod hub;
mod imports;
mod keeper;
mod launcher;
mod phones;
mod pool;
mod server;
mod shots;
mod volumes;
mod worker;

use std::env;
use std::error::Error;
use std::ffi::CStr;
use std::io;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use blikk_core::paths::Paths;
use blikk_import::process;
use crossbeam_channel::{bounded, select};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::FmtSpan;

use drives::Drives;
use hub::Hub;
use launcher::Launcher;
use pool::Pool;
use server::Server;

const IMPORTER: &CStr = c"blikk-import";
const USAGE: &str = "usage: blikk daemon";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("BLIKK_LOG").unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_span_events(FmtSpan::CLOSE)
        .with_writer(io::stderr)
        .init();
    let result = match env::args().nth(1).as_deref() {
        Some("daemon") => serve(),
        Some(process::COMMAND) => import(),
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

fn import() -> Result<(), Box<dyn Error>> {
    rustix::thread::set_name(IMPORTER)?;
    process::run(io::stdin(), io::stdout())?;
    Ok(())
}

fn serve() -> Result<(), Box<dyn Error>> {
    let paths = Paths::find()?;
    let server = Server::bind(&paths)?;
    let (launcher, pending) = Launcher::new();
    let (finished, result) = bounded(1);
    thread::spawn(move || {
        let result = serve_confined(paths, server, launcher).map_err(|error| error.to_string());
        drop(finished.send(result));
    });
    loop {
        select! {
            recv(pending) -> launch => match launch {
                Ok(launch) => launch.perform(),
                Err(_) => return Ok(result.recv()??),
            },
            recv(result) -> result => return Ok(result??),
        }
    }
}

fn serve_confined(paths: Paths, server: Server, launcher: Launcher) -> Result<(), Box<dyn Error>> {
    confine::to_own_folders(&paths)?;
    let drives = Drives::connect()
        .inspect_err(|error| tracing::warn!("new drives go unnoticed: {error}"))
        .ok();
    let pool = Pool::start(&paths.cache)?;
    let hub = Arc::new(Hub::open(paths, pool, drives, launcher)?);
    cache::tidy(&hub);
    volumes::watch(&hub)?;
    Hub::keep_libraries(&hub)?;
    drives::watch(&hub);
    phones::watch(&hub);
    server.run(&hub)?;
    Ok(())
}
