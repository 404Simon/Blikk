mod cache;
mod confine;
mod drives;
mod hub;
mod imports;
mod keeper;
mod launcher;
mod openings;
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
use blikk_core::protocol::VERSION;
use blikk_import::process;
use crossbeam_channel::{bounded, select};

use drives::Drives;
use hub::Hub;
use launcher::Launcher;
use pool::Pool;
use server::Server;

const IMPORTER: &CStr = c"blikk-import";
const USAGE: &str = "usage: blikk daemon";

fn main() -> ExitCode {
    let role = env::args().nth(1);
    let result = match role.as_deref() {
        Some("daemon") => start(),
        Some(process::COMMAND) => {
            blikk_log::to_stderr();
            import()
        }
        Some(worker::COMMAND) => {
            blikk_log::to_stderr();
            worker::run().map_err(Into::into)
        }
        _ => {
            blikk_log::to_stderr();
            Err(USAGE.into())
        }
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

fn start() -> Result<(), Box<dyn Error>> {
    let (paths, server) = claim().inspect_err(|_| blikk_log::to_stderr())?;
    blikk_log::to_file(&paths.service_log());
    tracing::info!("blikk {VERSION} starts");
    serve(paths, server)?;
    tracing::info!("blikk stops");
    Ok(())
}

fn claim() -> Result<(Paths, Server), Box<dyn Error>> {
    let paths = Paths::find()?;
    let server = Server::bind(&paths)?;
    Ok((paths, server))
}

fn serve(paths: Paths, server: Server) -> Result<(), Box<dyn Error>> {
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
