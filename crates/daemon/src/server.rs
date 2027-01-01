use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::thread;

use blikk_core::frame;
use blikk_core::paths::Paths;
use blikk_core::protocol::{Envelope, Frame, Hello, VERSION};
use crossbeam_channel::{Receiver, Sender, select, unbounded};

use crate::hub::Hub;

pub(crate) struct Server {
    listener: UnixListener,
    _lock: File,
}

impl Server {
    #[expect(
        clippy::disallowed_methods,
        reason = "the socket has its own folder outside every library"
    )]
    pub(crate) fn bind(paths: &Paths) -> io::Result<Self> {
        for folder in [&paths.runtime, &paths.cache, &paths.data] {
            fs::create_dir_all(folder)?;
        }
        let lock = File::create(paths.runtime.join("lock"))?;
        lock.try_lock()
            .map_err(|error| io::Error::other(format!("the service already runs: {error}")))?;
        let socket = paths.socket();
        match fs::remove_file(&socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        Ok(Self {
            listener: UnixListener::bind(socket)?,
            _lock: lock,
        })
    }

    pub(crate) fn run(self, hub: &Arc<Hub>) -> io::Result<()> {
        let (outdated, quit) = unbounded();
        let (accepted, streams) = unbounded();
        thread::spawn(move || {
            for stream in self.listener.incoming() {
                if accepted.send(stream).is_err() {
                    return;
                }
            }
        });
        loop {
            select! {
                recv(streams) -> stream => {
                    let stream = stream.map_err(io::Error::other)??;
                    let hub = Arc::clone(hub);
                    let outdated = outdated.clone();
                    thread::spawn(move || {
                        if let Err(error) = converse(&hub, &stream, &outdated) {
                            tracing::debug!("lost a connection: {error}");
                        }
                    });
                }
                recv(quit) -> _ => return Ok(()),
            }
        }
    }
}

fn converse(hub: &Arc<Hub>, stream: &UnixStream, outdated: &Sender<()>) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let Some(Hello { version }) = frame::read(&mut reader)? else {
        return Ok(());
    };
    if version != VERSION {
        return outdated.send(()).map_err(io::Error::other);
    }
    let (replies, finished) = unbounded();
    let events = hub.listen();
    let writer = BufWriter::new(stream.try_clone()?);
    thread::spawn(move || {
        if let Err(error) = write(writer, &events, &finished) {
            tracing::debug!("lost a connection: {error}");
        }
    });
    while let Some(Envelope { id, request }) = frame::read(&mut reader)? {
        let hub = Arc::clone(hub);
        let replies = replies.clone();
        thread::spawn(move || {
            let answer = Hub::answer(&hub, request).map_err(|error| error.to_string());
            drop(replies.send(Frame::Reply { id, answer }));
        });
    }
    Ok(())
}

fn write(
    mut writer: BufWriter<UnixStream>,
    events: &Receiver<Arc<Frame>>,
    replies: &Receiver<Frame>,
) -> io::Result<()> {
    loop {
        select! {
            recv(events) -> event => match event {
                Ok(event) => frame::write(&mut writer, &*event)?,
                Err(_) => return writer.get_ref().shutdown(std::net::Shutdown::Both),
            },
            recv(replies) -> reply => match reply {
                Ok(reply) => {
                    for event in events.try_iter() {
                        frame::write(&mut writer, &*event)?;
                    }
                    frame::write(&mut writer, &reply)?;
                }
                Err(_) => return Ok(()),
            },
        }
    }
}
