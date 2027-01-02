use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use blikk_core::client::{Answer, Client, Listener};
use blikk_core::import::{Import, Shot, ShotId, Source};
use blikk_core::item::{Album, Drive, Item, Library, LibraryId, Presence, Size, Thumbnail};
use blikk_core::paths::Paths;
use blikk_core::problem::Problem;
use blikk_core::protocol::{Event, Opened, Request, Response};
use blikk_core::timeline::Timeline;
use blikk_import::emulator::android::PHONE;
use blikk_import::emulator::iphone::Iphone;
use image::{Rgb, RgbImage};
use tempfile::TempDir;

const MUXER: &str = "usbmuxd";
const TIMEOUT: Duration = Duration::from_secs(20);

struct Forward(Sender<Option<Event>>);

impl Listener for Forward {
    fn on_event(&mut self, event: Event) {
        drop(self.0.send(Some(event)));
    }

    fn on_lost(&mut self) {
        drop(self.0.send(None));
    }
}

pub(crate) struct View {
    client: Client,
    events: Receiver<Option<Event>>,
    patience: Duration,
    pub(crate) timeline: Timeline,
    pub(crate) libraries: Vec<Library>,
    pub(crate) albums: Vec<Album>,
    pub(crate) new_drives: Vec<Drive>,
    pub(crate) sources: Vec<Source>,
    pub(crate) arrivals: usize,
    pub(crate) moves: usize,
    pub(crate) import: Option<Import>,
    pub(crate) shots: Vec<Shot>,
}

impl View {
    fn open(paths: &Paths) -> Self {
        let (sender, events) = channel();
        Self {
            client: Client::connect(paths, Forward(sender)).unwrap(),
            events,
            patience: TIMEOUT,
            timeline: Timeline::default(),
            libraries: Vec::new(),
            albums: Vec::new(),
            new_drives: Vec::new(),
            sources: Vec::new(),
            arrivals: 0,
            moves: 0,
            import: None,
            shots: Vec::new(),
        }
    }

    pub(crate) fn with_patience(mut self, patience: Duration) -> Self {
        self.patience = patience;
        self
    }

    pub(crate) fn ask(&self, request: Request) -> Answer {
        let (sender, answer) = channel();
        self.client
            .send(request, move |answer| drop(sender.send(answer)));
        answer
            .recv_timeout(self.patience)
            .unwrap_or(Err(Problem::Unresponsive))
    }

    pub(crate) fn open_shot(&self, shot: ShotId) -> Result<(Opened, Option<Size>), Problem> {
        let mut before = 0;
        loop {
            let answer = self.ask(Request::OpenShot(shot))?;
            if let Response::ShotOpened { opened, size } = answer {
                return Ok((opened, size));
            }
            let Response::Arriving { done, total } = answer else {
                panic!("{answer:?}");
            };
            assert!(before < done && done < total, "{before} {done} {total}");
            before = done;
        }
    }

    pub(crate) fn leave_right_after(self, request: Request) {
        self.client.send(request, drop);
    }

    pub(crate) fn wait_until(&mut self, what: &str, is_done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + self.patience;
        while !is_done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = self.events.recv_timeout(left).unwrap_or_else(|_| {
                panic!(
                    "{what} did not happen: {:?} {:?}",
                    self.timeline, self.import
                )
            });
            match event.expect("the service is running") {
                Event::Snapshot(snapshot) => {
                    self.timeline = Timeline::new(snapshot.items);
                    self.libraries = snapshot.libraries;
                    self.albums = snapshot.albums;
                    self.new_drives = snapshot.new_drives;
                    self.sources = snapshot.sources;
                    self.import = snapshot.import;
                    self.shots = snapshot.shots;
                }
                Event::Libraries(libraries) => self.libraries = libraries,
                Event::Albums(albums) => self.albums = albums,
                Event::NewDrives(drives) => self.new_drives = drives,
                Event::Items(change) => self.timeline.apply(change),
                Event::Moved(_) => self.moves += 1,
                Event::Sources(sources) => {
                    let is_new = |source: &&Source| !self.sources.contains(source);
                    self.arrivals += sources.iter().filter(is_new).count();
                    self.sources = sources;
                }
                Event::Import(import) => {
                    let copying = import.as_ref().and_then(|import| import.copying);
                    let copying = copying.unwrap_or_default();
                    assert!(copying.done <= copying.total, "{copying:?}");
                    assert!(copying.done_bytes <= copying.total_bytes, "{copying:?}");
                    self.import = import;
                }
                Event::Shots(shots) => self.shots = shots,
                Event::ShotStates(states) => {
                    for (id, state) in states {
                        self.shots[usize::try_from(id.0).unwrap()].state = state;
                    }
                }
            }
        }
    }

    pub(crate) fn wait_for_thumbnails(&mut self, count: usize) {
        self.wait_until("drawing every thumbnail", |view| {
            view.items().len() == count
                && view
                    .items()
                    .iter()
                    .all(|item| item.thumbnail != Thumbnail::Pending)
                && view
                    .libraries
                    .iter()
                    .all(|library| library.progress.is_none())
        });
    }

    pub(crate) fn wait_for_presence(&mut self, presence: Presence) {
        self.wait_until("connecting or disconnecting", |view| {
            let mut libraries = view.libraries.iter();
            !view.libraries.is_empty() && libraries.all(|library| library.presence == presence)
        });
    }

    pub(crate) fn items(&self) -> &[Item] {
        self.timeline.items()
    }
}

enum Phones {
    Iphone,
    Android,
    Real,
}

pub(crate) struct Bench {
    home: TempDir,
    drive: TempDir,
    pub(crate) paths: Paths,
    program: PathBuf,
    phones: Phones,
    service: Option<Child>,
}

impl Bench {
    pub(crate) fn start() -> Self {
        Self::prepare().launch()
    }

    pub(crate) fn prepare() -> Self {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let drive = tempfile::tempdir().unwrap();
        fs::create_dir(drive.path().join("pictures")).unwrap();
        let root = home.path();
        let paths = Paths {
            data: root.join("data/blikk"),
            cache: root.join("cache/blikk"),
            state: root.join("state/blikk"),
            runtime: root.join("runtime/blikk"),
        };
        fs::create_dir_all(&paths.data).unwrap();
        Self {
            home,
            drive,
            paths,
            program: PathBuf::from(env!("CARGO_BIN_EXE_blikk")),
            phones: Phones::Iphone,
            service: None,
        }
    }

    pub(crate) fn with_phone(mut self) -> Self {
        self.phones = Phones::Android;
        self
    }

    pub(crate) fn with_real_phones(mut self, program: PathBuf) -> Self {
        self.phones = Phones::Real;
        self.program = program;
        self
    }

    pub(crate) fn phone(&self) -> PathBuf {
        self.home.path().join("phone")
    }

    pub(crate) fn iphone(&self) -> Iphone {
        Iphone::start(&self.home.path().join(MUXER), &self.phone()).unwrap()
    }

    pub(crate) fn launch(mut self) -> Self {
        self.service = Some(self.spawn());
        self
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "this copies the program, not a photo"
    )]
    pub(crate) fn launch_copy(mut self) -> Self {
        let copy = self.home.path().join("blikk");
        fs::copy(&self.program, &copy).unwrap();
        self.program = copy;
        self.launch()
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "this removes the copied program, not a photo"
    )]
    pub(crate) fn remove_program(&self) {
        fs::remove_file(&self.program).unwrap();
    }

    fn spawn(&self) -> Child {
        let root = self.home.path();
        let mut service = Command::new(&self.program);
        service
            .arg("daemon")
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_RUNTIME_DIR", root.join("runtime"))
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", self.bus().display()),
            )
            .stdin(Stdio::null());
        if !matches!(self.phones, Phones::Real) {
            let muxer = format!("UNIX:{}", root.join(MUXER).display());
            service.env("USBMUXD_SOCKET_ADDRESS", muxer);
        }
        if matches!(self.phones, Phones::Android) {
            service.env(PHONE, self.phone());
        }
        let mut service = service.spawn().unwrap();
        while UnixStream::connect(self.paths.socket()).is_err() {
            assert_eq!(service.try_wait().unwrap(), None, "the service stopped");
            thread::sleep(Duration::from_millis(2));
        }
        service
    }

    pub(crate) fn bus(&self) -> PathBuf {
        self.home.path().join("bus")
    }

    pub(crate) fn kill(&mut self) {
        if let Some(mut service) = self.service.take() {
            service.kill().unwrap();
            service.wait().unwrap();
        }
    }

    pub(crate) fn kill_and_restart(&mut self) {
        self.kill();
        self.restart();
    }

    pub(crate) fn restart(&mut self) {
        self.service = Some(self.spawn());
    }

    pub(crate) fn process(&self) -> u32 {
        self.service.as_ref().unwrap().id()
    }

    pub(crate) fn view(&self) -> View {
        View::open(&self.paths)
    }

    pub(crate) fn pictures(&self) -> PathBuf {
        self.drive.path().join("pictures")
    }

    pub(crate) fn add_library(&self, view: &View) -> LibraryId {
        let request = Request::AddLibrary {
            name: "Pictures".to_owned(),
            folder: self.pictures(),
        };
        let Response::LibraryAdded(library) = view.ask(request).unwrap() else {
            panic!("the library was not added");
        };
        library
    }

    pub(crate) fn photo(&self, name: &str, shade: u8) -> PathBuf {
        photo(&self.pictures().join(name), shade)
    }

    pub(crate) fn beside(&self, name: &str) -> PathBuf {
        self.drive.path().join(name)
    }

    pub(crate) fn contents(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut contents = BTreeMap::new();
        let mut folders = vec![self.pictures()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    match fs::read(&path) {
                        Ok(bytes) => drop(contents.insert(path, bytes)),
                        Err(error) => assert_eq!(error.kind(), ErrorKind::NotFound, "{path:?}"),
                    }
                }
            }
        }
        contents
    }
}

pub(crate) fn photo(path: &Path, shade: u8) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    RgbImage::from_pixel(64, 48, Rgb([shade, 90, 90]))
        .save(path)
        .unwrap();
    path.to_owned()
}

pub(crate) fn wait_until(what: &str, is_done: impl Fn() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !is_done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        thread::sleep(Duration::from_millis(5));
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.kill();
    }
}
