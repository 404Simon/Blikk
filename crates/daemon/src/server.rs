use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::thread;

use blikk_core::frame;
use blikk_core::paths::Paths;
use blikk_core::protocol::{Envelope, Frame, Hello, Request, VERSION};
use crossbeam_channel::{Receiver, Sender, select, unbounded};

use crate::hub::{Error, Hub};
use crate::imports::Guest;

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
        for folder in [&paths.runtime, &paths.cache, &paths.state, &paths.data] {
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
                        if let Err(error) = converse(hub, &stream, &outdated) {
                            tracing::debug!("lost a connection: {error}");
                        }
                    });
                }
                recv(quit) -> _ => return Ok(()),
            }
        }
    }
}

fn converse(hub: Arc<Hub>, stream: &UnixStream, outdated: &Sender<()>) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let Some(Hello { version }) = frame::read(&mut reader)? else {
        return Ok(());
    };
    if version != VERSION {
        tracing::info!("stopping for an app of version {version}");
        return outdated.send(()).map_err(io::Error::other);
    }
    let guest = Guest::arrive(hub);
    let (replies, finished) = unbounded();
    let mut writer = BufWriter::new(stream.try_clone()?);
    let events = Hub::listen(guest.hub());
    thread::spawn(move || {
        if let Err(error) = write(&mut writer, &events.frames, &finished) {
            tracing::debug!("lost a connection: {error}");
            drop(writer.get_ref().shutdown(Shutdown::Both));
        }
    });
    while let Some(Envelope { id, request }) = frame::read(&mut reader)? {
        let hub = Arc::clone(guest.hub());
        let replies = replies.clone();
        let takes_long = takes_long(&request);
        let reply = move || {
            let asked = described(&request);
            let answer = Hub::answer(&hub, request).map_err(|error| {
                if matches!(error, Error::NoImport) {
                    tracing::debug!("could not {asked}: {error}");
                } else {
                    tracing::warn!("could not {asked}: {error}");
                }
                error.problem()
            });
            drop(replies.send(Frame::Reply { id, answer }));
        };
        if takes_long {
            thread::spawn(reply);
        } else {
            reply();
        }
    }
    Ok(())
}

fn described(request: &Request) -> String {
    match request {
        Request::AddLibrary { folder, .. } => format!("add the library {}", folder.display()),
        Request::RenameLibrary { library, .. } => format!("rename library {}", library.0),
        Request::ForgetLibrary(library) => format!("forget library {}", library.0),
        Request::OpenDrive { .. } => "open a drive".to_owned(),
        Request::IgnoreDrive { .. } => "ignore a drive".to_owned(),
        Request::CreateAlbum { .. } => "create an album".to_owned(),
        Request::RenameAlbum { album, .. } => format!("rename album {}", album.0),
        Request::DeleteAlbum(album) => format!("delete album {}", album.0),
        Request::AddToAlbum { album, .. } => format!("add to album {}", album.0),
        Request::RemoveFromAlbum { album, .. } => format!("remove from album {}", album.0),
        Request::Open(item) => format!("open item {}", item.0),
        Request::Browse { library, folder } => {
            format!("browse {} in library {}", folder.display(), library.0)
        }
        Request::FindFolder(item) => format!("find the folder of item {}", item.0),
        Request::Locate(library) => format!("locate library {}", library.0),
        Request::ChooseFolder { folder, .. } => format!("choose the folder {}", folder.display()),
        Request::OpenImport { library, .. } => format!("open an import into {}", library.0),
        Request::LeaveImport => "leave the import".to_owned(),
        Request::Folders(parent) => format!("list the folders in {}", parent.display()),
        Request::Scan(_) => "choose the folders of a device".to_owned(),
        Request::Preview(shot) => format!("preview shot {}", shot.0),
        Request::OpenShot(shot) => format!("open shot {}", shot.0),
        Request::Copy(copy) => format!("copy {} shots", copy.shots.len()),
        Request::ContinueCopying => "continue copying".to_owned(),
        Request::StopCopying => "stop copying".to_owned(),
    }
}

const fn takes_long(request: &Request) -> bool {
    matches!(
        request,
        Request::Open(_)
            | Request::Browse { .. }
            | Request::Preview(_)
            | Request::OpenShot(_)
            | Request::Folders(_)
            | Request::OpenDrive { .. }
    )
}

fn write(
    writer: &mut BufWriter<UnixStream>,
    events: &Receiver<Arc<Frame>>,
    replies: &Receiver<Frame>,
) -> io::Result<()> {
    loop {
        select! {
            recv(events) -> event => match event {
                Ok(event) => frame::write(writer, &*event)?,
                Err(_) => return Err(io::Error::other("it does not keep up")),
            },
            recv(replies) -> reply => match reply {
                Ok(reply) => {
                    for event in events.try_iter() {
                        frame::write(writer, &*event)?;
                    }
                    frame::write(writer, &reply)?;
                }
                Err(_) => return Ok(()),
            },
        }
    }
}
