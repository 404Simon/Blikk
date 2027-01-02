use std::fs;
use std::io::BufReader;
use std::iter;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use blikk_core::client::{Client, Listener};
use blikk_core::frame;
use blikk_core::item::{
    Album, AlbumId, Item, ItemId, Kind, Library, LibraryId, LocalTime, Place, Presence, Size,
    Thumbnail,
};
use blikk_core::paths::Paths;
use blikk_core::problem::Problem;
use blikk_core::protocol::{Envelope, Event, Frame, Hello, Opened, Request, Response, Snapshot};
use gstreamer::prelude::*;
use image::{Rgb, RgbImage};
use rune::prefs::Prefs;
use rune::{A11yAuditOptions, A11yAuditRule, ElementInfo, Env, Key, KeyEvent, Mods, Runtime};
use tempfile::TempDir;

use crate::link::Forward;
use crate::preferences::Preferences;
use crate::state::State;
use crate::{SIZE, app};

const FRAME: f64 = 1.0 / 60.0;
const TIMEOUT: Duration = Duration::from_secs(5);
const DAY: i64 = 86_400;
pub(super) const START: i64 = 20_000 * DAY;

const LAST: &str = "the bench waits for this one";

struct Heard {
    forward: Forward,
    heard: Sender<()>,
}

impl Listener for Heard {
    fn on_event(&mut self, event: Event) {
        self.forward.on_event(event);
        self.heard.send(()).unwrap();
    }

    fn on_lost(&mut self) {
        self.forward.on_lost();
    }
}

pub(super) struct Bench {
    pub(super) rt: Runtime<State>,
    service: UnixStream,
    requests: Receiver<Envelope>,
    heard: Receiver<()>,
    answered: u64,
    folder: TempDir,
}

pub(super) fn library(id: i64, presence: Presence) -> Library {
    Library {
        id: LibraryId(id),
        name: format!("Library {id}"),
        place: match presence {
            Presence::Online => Place::Folder(PathBuf::from("/home/ada/Pictures")),
            Presence::Offline => Place::Drive {
                volume: "0A1B".to_owned(),
                folder: PathBuf::from("DCIM"),
            },
        },
        presence,
        progress: None,
    }
}

pub(super) fn photo(id: i64, library: i64, days_ago: i64) -> Item {
    Item {
        id: ItemId(id),
        library: LibraryId(library),
        taken: LocalTime(START - days_ago * DAY - id),
        size: Some(Size {
            width: 3000,
            height: 2000,
        }),
        kind: Kind::Photo,
        thumbnail: Thumbnail::Ready { version: 1 },
    }
}

pub(super) fn photos(count: i64, per_day: i64) -> Vec<Item> {
    (1..=count)
        .map(|id| photo(id, 1, (id - 1) / per_day))
        .collect()
}

pub(super) fn album(id: i64, items: &[i64]) -> Album {
    Album {
        id: AlbumId(id),
        name: format!("Album {id}"),
        items: items.iter().copied().map(ItemId).collect(),
    }
}

pub(super) fn snapshot(items: Vec<Item>) -> Snapshot {
    Snapshot {
        libraries: vec![library(1, Presence::Online)],
        albums: vec![album(1, &[2, 3]), album(2, &[])],
        items,
        ..Snapshot::default()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Screen {
    pub(super) size: (f32, f32),
    pub(super) dark: bool,
    pub(super) language: &'static str,
}

pub(super) const USUAL: Screen = Screen {
    size: SIZE,
    dark: true,
    language: "en",
};

impl Bench {
    pub(super) fn new(screen: Screen, snapshot: Snapshot) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::within(folder.path());
        for item in snapshot.items.iter().take(20) {
            let path = paths.thumbnail(item.id, 1);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            RgbImage::from_pixel(48, 32, Rgb([180, 120, 60]))
                .save(path)
                .unwrap();
        }
        let environment = Env {
            system_dark: screen.dark,
            ..Env::default()
        };
        let mut preferences = Preferences::new(Prefs::memory());
        preferences.set_language(Some(screen.language));
        let app = app(paths, preferences);
        let handle = app.handle();
        let mut rt = app.headless_runtime(screen.size, environment);
        rt.frame(0.0);
        let (ours, service) = UnixStream::pair().unwrap();
        let (sender, requests) = channel();
        let mut reader = BufReader::new(service.try_clone().unwrap());
        thread::spawn(move || {
            let hello: Option<Hello> = frame::read(&mut reader).unwrap();
            assert!(hello.is_some());
            while let Ok(Some(envelope)) = frame::read(&mut reader) {
                if sender.send(envelope).is_err() {
                    return;
                }
            }
        });
        let (sender, heard) = channel();
        let listener = Heard {
            forward: Forward::new(handle, channel().1, channel().0),
            heard: sender,
        };
        let client = Client::over(ours, listener).unwrap();
        rt.state.link.connected(Arc::new(client));
        let mut bench = Self {
            rt,
            service,
            requests,
            heard,
            answered: 0,
            folder,
        };
        bench.tell(Event::Snapshot(Box::new(snapshot)));
        bench.wait_until("loading", |bench| bench.rt.state.is_loaded);
        bench
    }

    pub(super) fn tell(&mut self, event: Event) {
        frame::write(&mut self.service, &Frame::Event(event)).unwrap();
        self.heard.recv_timeout(TIMEOUT).unwrap();
        self.settle();
    }

    pub(super) fn request(&mut self) -> Request {
        let envelope = self.requests.recv_timeout(TIMEOUT).unwrap();
        self.answered = envelope.id;
        envelope.request
    }

    pub(super) fn waiting_requests(&mut self) -> Vec<Request> {
        let last = Request::IgnoreDrive {
            volume: LAST.to_owned(),
        };
        self.rt.state.link.send(last.clone(), |_, _, _| {});
        let envelopes: Vec<_> = iter::from_fn(|| self.requests.recv_timeout(TIMEOUT).ok())
            .take_while(|envelope| envelope.request != last)
            .collect();
        if let Some(last) = envelopes.last() {
            self.answered = last.id;
        }
        let requests = envelopes.into_iter();
        requests.map(|envelope| envelope.request).collect()
    }

    pub(super) fn answer(&mut self, answer: Result<Response, Problem>) {
        let id = self.answered;
        frame::write(&mut self.service, &Frame::Reply { id, answer }).unwrap();
        let drives = self.rt.state.new_drives.clone();
        self.tell(Event::NewDrives(drives));
    }

    pub(super) fn video(&self, turn: u32) -> PathBuf {
        gstreamer::init().unwrap();
        let path = self.folder.path().join("video.mov");
        let pipeline = gstreamer::parse::launch(&format!(
            "videotestsrc num-buffers=3 ! video/x-raw,width=64,height=48,framerate=1/1
             ! jpegenc ! taginject tags=image-orientation=rotate-{turn} ! qtmux ! filesink location=\"{}\"",
            path.display()
        ))
        .unwrap();
        pipeline.set_state(gstreamer::State::Playing).unwrap();
        let ended = pipeline.bus().unwrap().timed_pop_filtered(
            gstreamer::ClockTime::from_seconds(5),
            &[gstreamer::MessageType::Eos, gstreamer::MessageType::Error],
        );
        pipeline.set_state(gstreamer::State::Null).unwrap();
        assert_eq!(ended.unwrap().type_(), gstreamer::MessageType::Eos);
        path
    }

    pub(super) fn wait_seconds(&mut self, seconds: f64) {
        self.rt.frame(seconds / 2.0);
        self.rt.frame(seconds / 2.0);
    }

    pub(super) fn answer_open(&mut self) -> ItemId {
        let Request::Open(item) = self.request() else {
            panic!("the viewer did not open a photo");
        };
        let file = PathBuf::from(format!("/home/ada/Pictures/{}.jpg", item.0));
        self.answer(Ok(Response::Opened(Opened {
            display: file.clone(),
            file,
            motion: None,
            bytes: 2_500_000,
        })));
        item
    }

    pub(super) fn settle(&mut self) {
        self.rt.frame(FRAME);
        self.rt.settle_all();
        self.rt.frame(FRAME);
    }

    pub(super) fn wait_until(&mut self, what: &str, is_done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !is_done(self) {
            assert!(Instant::now() < deadline, "{what} did not happen");
            thread::sleep(Duration::from_millis(2));
            self.settle();
        }
    }

    pub(super) fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.settle();
    }

    pub(super) fn reveal(&mut self, key: &'static str) {
        self.rt.update(|_, tx| tx.focus_and_reveal(key, false));
        self.settle();
    }

    pub(super) fn press(&mut self, key: Key) {
        self.press_with(key, Mods::default());
    }

    pub(super) fn press_with(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.settle();
    }

    pub(super) fn write(&mut self, text: &str) {
        for letter in text.chars() {
            self.press(Key::Text(letter.to_string()));
        }
    }

    pub(super) fn element(&self, key: &str) -> Option<ElementInfo> {
        let mut elements = self.rt.elements().into_iter();
        elements.find(|element| element.key.as_deref() == Some(key))
    }

    pub(super) fn has(&self, key: &str) -> bool {
        self.element(key).is_some()
    }

    pub(super) fn shows(&self, content: &str) -> bool {
        let mut elements = self.rt.elements().into_iter();
        elements.any(|element| element.text.is_some_and(|text| text.contains(content)))
    }

    pub(super) fn problems(&self, width: f32) -> Vec<String> {
        let options = A11yAuditOptions::new().disable(A11yAuditRule::LabelInNameMismatch);
        let audit = self.rt.a11y_audit_with(&options).into_iter().map(|issue| {
            format!(
                "{:?} {:?} {}: {}",
                issue.rule, issue.key, issue.role, issue.detail
            )
        });
        let elements = self.rt.elements().into_iter();
        let outside = elements
            .filter(|element| element.focusable)
            .filter_map(|control| {
                let [x, _, control_width, _] = control.rect;
                let fits = x > -0.5 && x + control_width < width + 0.5;
                (!fits).then(|| format!("{:?} is outside: {:?}", control.key, control.rect))
            });
        audit.chain(outside).collect()
    }
}
