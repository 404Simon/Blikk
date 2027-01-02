mod page;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use blikk_core::client::Answer;
use blikk_core::import::{Shot, ShotId, ShotKind};
use blikk_core::item::{Item, ItemId, Kind, LocalTime, Size};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Opened, Request, Response};
use rune::{Live, Phase, Player, PlayerState, Tx, Waker};

use crate::camera::{Camera, Frame, fit};
use crate::state::State;

pub(crate) use page::view;

const INFO: f32 = 280.0;
const REST_SECONDS: f64 = 3.0;
const TICK: Duration = Duration::from_millis(200);
const CLOSE_UP: f32 = 2.5;
const LARGEST_PIXEL: f32 = 4.0;
const SEEK_STEP: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Target {
    Item(ItemId),
    Shot(ShotId),
}

#[derive(Clone, Copy)]
enum Subject<'a> {
    Item(&'a Item),
    Shot(&'a Shot),
}

impl Subject<'_> {
    const fn target(self) -> Target {
        match self {
            Self::Item(item) => Target::Item(item.id),
            Self::Shot(shot) => Target::Shot(shot.id),
        }
    }

    const fn taken(self) -> LocalTime {
        match self {
            Self::Item(item) => item.taken,
            Self::Shot(shot) => shot.taken,
        }
    }

    const fn is_video(self) -> bool {
        match self {
            Self::Item(item) => matches!(item.kind, Kind::Video { .. }),
            Self::Shot(shot) => matches!(shot.kind, ShotKind::Video),
        }
    }

    fn seconds(self) -> Option<f64> {
        match self {
            Self::Item(Item {
                kind: Kind::Video { milliseconds },
                ..
            }) => Some(f64::from(*milliseconds) / 1000.0),
            Self::Item(_) | Self::Shot(_) => None,
        }
    }
}

pub(crate) struct Clip {
    pub(crate) player: Player,
    seen: (PlayerState, f64),
    is_motion: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sound {
    volume: f32,
    pub(crate) is_muted: bool,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            volume: 1.0,
            is_muted: false,
        }
    }
}

impl Sound {
    fn apply(self, player: &Player) {
        player.set_volume(self.volume);
        player.set_muted(self.is_muted);
    }
}

pub(crate) struct Viewer {
    pub(crate) target: Target,
    opened: HashMap<Target, Result<Opened, Problem>>,
    sizes: HashMap<ShotId, Size>,
    asked: HashSet<ShotId>,
    arriving: Option<(u64, u64)>,
    pub(crate) camera: Camera,
    dragged: [f32; 2],
    scale: Live<f32>,
    offset: Live<[f32; 2]>,
    pub(crate) clip: Option<Clip>,
    seeking: Option<f64>,
    pub(crate) sound: Sound,
    is_held: bool,
    has_info: bool,
    controls_until: Option<f64>,
    needs_detail: bool,
    waker: Option<Waker>,
}

impl Viewer {
    fn new(target: Target, sound: Sound, waker: Option<Waker>, clock: f64) -> Self {
        Self {
            target,
            opened: HashMap::new(),
            sizes: HashMap::new(),
            asked: HashSet::new(),
            arriving: None,
            camera: Camera::default(),
            dragged: [0.0, 0.0],
            scale: Live::new(1.0),
            offset: Live::new([0.0, 0.0]),
            clip: None,
            seeking: None,
            sound,
            is_held: false,
            has_info: false,
            controls_until: Some(clock + REST_SECONDS),
            needs_detail: false,
            waker,
        }
    }

    const fn has_shot(&self) -> bool {
        matches!(self.target, Target::Shot(_))
    }

    fn look(&mut self, camera: Camera) {
        self.camera = camera;
        self.scale.set(camera.zoom);
        self.offset.set(camera.offset);
    }

    fn go_to(&mut self, target: Target) {
        self.target = target;
        self.arriving = None;
        self.camera = Camera::default();
        self.scale.snap(1.0);
        self.offset.snap([0.0, 0.0]);
        self.clip = None;
        self.seeking = None;
        self.is_held = false;
        self.needs_detail = false;
    }

    fn start(&mut self, path: &Path, is_motion: bool) {
        let player = Player::file(path);
        if let Some(waker) = &self.waker {
            player.set_waker(Waker::clone(waker));
        }
        self.sound.apply(&player);
        player.play();
        self.clip = Some(Clip {
            seen: (player.state(), 0.0),
            player,
            is_motion,
        });
    }

    fn hold(&mut self, phase: Phase, tx: &mut Tx) {
        self.is_held = phase != Phase::Up;
        self.show_controls(tx);
    }

    fn show_controls(&mut self, tx: &mut Tx) -> bool {
        tx.wake_after(Duration::from_secs_f64(REST_SECONDS));
        let until = tx.clock() + REST_SECONDS;
        self.controls_until.replace(until).is_none()
    }

    pub(crate) fn poll(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(clip) = &mut self.clip {
            let state = clip.player.state();
            if let PlayerState::Failed(error) = &state
                && state != clip.seen.0
            {
                tracing::warn!("could not play {:?}: {error}", self.target);
            }
            if clip.is_motion && matches!(state, PlayerState::Ended | PlayerState::Failed(_)) {
                self.clip = None;
                changed = true;
            } else {
                if clip.player.is_playing() {
                    tx.wake_after(TICK);
                }
                let now = (state, clip.player.time());
                changed = clip.seen != now;
                clip.seen = now;
            }
        }
        let is_resting = self.controls_until.is_some_and(|until| clock >= until);
        if is_resting && !self.has_info && !self.is_held {
            self.controls_until = None;
            changed = true;
        }
        changed
    }

    pub(crate) fn set_sound(&mut self, sound: Sound) {
        self.sound = sound;
        if let Some(clip) = &self.clip {
            sound.apply(&clip.player);
        }
    }

    pub(crate) fn toggle_sound(&mut self) {
        self.set_sound(Sound {
            is_muted: !self.sound.is_muted,
            ..self.sound
        });
    }

    pub(crate) fn seek_by(&self, steps: f64) -> bool {
        let Some(clip) = self.clip.as_ref().filter(|clip| !clip.is_motion) else {
            return false;
        };
        let end = clip.player.duration().unwrap_or(0.0);
        let time = clip.player.time() + steps * SEEK_STEP;
        clip.player.seek(time.clamp(0.0, end));
        true
    }

    pub(crate) fn toggle_playing(&mut self) {
        if let Some(clip) = &self.clip {
            if clip.is_motion {
                self.clip = None;
            } else if clip.player.is_playing() {
                clip.player.pause();
            } else {
                clip.player.play();
            }
            return;
        }
        if let Some(motion) = self.motion().map(Path::to_owned) {
            self.start(&motion, true);
        }
    }

    fn motion(&self) -> Option<&Path> {
        self.opened
            .get(&self.target)?
            .as_ref()
            .ok()?
            .motion
            .as_deref()
    }

    fn size_of(&self, subject: Subject) -> Option<Size> {
        match subject {
            Subject::Item(item) => item.size,
            Subject::Shot(shot) => self.sizes.get(&shot.id).copied(),
        }
    }
}

impl State {
    pub(crate) fn open_viewer(&mut self, target: Target, tx: &mut Tx) {
        self.viewer = Some(Viewer::new(
            target,
            self.sound,
            self.waker.clone(),
            tx.clock(),
        ));
        tx.wake_after(Duration::from_secs_f64(REST_SECONDS));
        self.load_viewed(tx);
    }

    pub(crate) fn close_viewer(&mut self, tx: &mut Tx) {
        if let Some(target) = self.leave_viewer(tx) {
            self.reveal(target, tx);
        }
    }

    pub(crate) fn leave_viewer(&mut self, tx: &mut Tx) -> Option<Target> {
        let viewer = self.viewer.take()?;
        if let Some(pictures) = &self.pictures {
            pictures.forget_photos();
        }
        self.sound = viewer.sound;
        tx.set_full_screen(false);
        Some(viewer.target)
    }

    pub(crate) fn leave_shot(&mut self, tx: &mut Tx) {
        if self.viewer.as_ref().is_some_and(Viewer::has_shot) {
            self.leave_viewer(tx);
        }
    }

    pub(crate) fn close_lost_viewer(&mut self, tx: &mut Tx) {
        let target = self.viewer.as_ref().map(|viewer| viewer.target);
        if target.is_some_and(|target| self.place_of(target).is_none()) {
            self.close_viewer(tx);
        }
    }

    pub(crate) fn view_beside(&mut self, step: isize, tx: &mut Tx) -> bool {
        let next = self.beside_viewed(step).map(Subject::target);
        let Some((viewer, next)) = self.viewer.as_mut().zip(next) else {
            return false;
        };
        viewer.go_to(next);
        tx.instant();
        self.load_viewed(tx);
        true
    }

    fn beside_viewed(&self, step: isize) -> Option<Subject<'_>> {
        let target = self.viewer.as_ref()?.target;
        let index = self.place_of(target)?.checked_add_signed(step)?;
        match target {
            Target::Item(_) => self.shown.get(index).map(Subject::Item),
            Target::Shot(_) => self.importing.shown.get(index).map(Subject::Shot),
        }
    }

    pub(crate) fn view_again(&mut self, tx: &Tx) {
        if let Some(viewer) = &mut self.viewer {
            viewer.opened.retain(|_, opened| opened.is_ok());
        }
        self.load_viewed(tx);
    }

    fn load_viewed(&mut self, tx: &Tx) {
        let near = [0, 1, -1].map(|step| self.beside_viewed(step).map(Subject::target));
        if let Some(viewer) = &mut self.viewer {
            viewer.opened.retain(|item, _| near.contains(&Some(*item)));
        }
        let pixels = [self.window.0, self.window.1].map(|side| side * tx.scale());
        for target in near.into_iter().flatten() {
            let viewer = self.viewer.as_ref();
            if let Some(known) = viewer.and_then(|viewer| viewer.opened.get(&target)) {
                let known = known.clone();
                let handle = move |s: &mut Self, _: &mut Tx| s.opened(target, known, pixels);
                self.link.later(handle);
                continue;
            }
            match target {
                Target::Item(item) => {
                    self.link
                        .send(Request::Open(item), move |s, answer, _| match answer {
                            Ok(Response::Opened(opened)) => s.opened(target, Ok(opened), pixels),
                            Ok(_) => {}
                            Err(error) => s.opened(target, Err(error), pixels),
                        });
                }
                Target::Shot(shot) if self.is_shot_wanted(shot) => self.open_shot(shot, pixels),
                Target::Shot(_) => {}
            }
        }
    }

    fn is_shot_wanted(&self, shot: ShotId) -> bool {
        let Some(viewer) = &self.viewer else {
            return false;
        };
        let target = Target::Shot(shot);
        let is_small_neighbour = || {
            let mut beside = [1, -1]
                .into_iter()
                .filter_map(|step| self.beside_viewed(step));
            beside.any(|subject| subject.target() == target && !subject.is_video())
        };
        viewer.target == target
            || (viewer.opened.contains_key(&viewer.target) && is_small_neighbour())
    }

    fn open_shot(&mut self, shot: ShotId, pixels: [f32; 2]) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if !viewer.asked.insert(shot) {
            return;
        }
        let listing = self.importing.listing;
        self.link
            .send(Request::OpenShot(shot), move |s, answer, tx| {
                if s.importing.listing == listing {
                    s.shot_answered(shot, answer, pixels, tx);
                }
            });
    }

    fn shot_answered(&mut self, shot: ShotId, answer: Answer, pixels: [f32; 2], tx: &Tx) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        viewer.asked.remove(&shot);
        let target = Target::Shot(shot);
        let opened = match answer {
            Ok(Response::Arriving { done, total }) => {
                if viewer.target == target {
                    viewer.arriving = Some((done, total));
                }
                if self.is_shot_wanted(shot) {
                    self.open_shot(shot, pixels);
                }
                return;
            }
            Ok(Response::ShotOpened { opened, size }) => {
                viewer.sizes.extend(size.map(|size| (shot, size)));
                Ok(opened)
            }
            Ok(_) => return,
            Err(error) => Err(error),
        };
        let is_viewed = viewer.target == target;
        self.opened(target, opened, pixels);
        if is_viewed {
            self.load_viewed(tx);
        }
    }

    fn opened(&mut self, target: Target, opened: Result<Opened, Problem>, pixels: [f32; 2]) {
        let mut near = [0, 1, -1]
            .into_iter()
            .filter_map(|step| self.beside_viewed(step));
        let Some(is_video) = near
            .find(|subject| subject.target() == target)
            .map(Subject::is_video)
        else {
            return;
        };
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if let Ok(opened) = &opened {
            if !is_video {
                if let Some(pictures) = &self.pictures {
                    pictures.fitted(&opened.display, pixels);
                }
            } else if viewer.target == target && viewer.clip.is_none() {
                viewer.start(&opened.file, false);
            }
        }
        viewer.opened.insert(target, opened);
    }

    pub(crate) fn zoom(&mut self, change: impl FnOnce(Camera, &Frame) -> Camera, tx: &mut Tx) {
        let Some((viewer, frame)) = self.framed() else {
            return;
        };
        let camera = change(viewer.camera, &frame);
        let was_zoomed = viewer.camera.is_zoomed();
        viewer.look(camera);
        let needs_detail = viewer.needs_detail || camera.is_zoomed();
        if needs_detail == viewer.needs_detail && was_zoomed == camera.is_zoomed() {
            tx.live_only();
        }
        viewer.needs_detail = needs_detail;
    }

    pub(crate) fn toggle_info(&mut self) {
        if let Some(viewer) = &mut self.viewer
            && !viewer.has_shot()
        {
            viewer.has_info = !viewer.has_info;
        }
        self.keep_in_view();
    }

    pub(crate) fn keep_in_view(&mut self) {
        if let Some((viewer, frame)) = self.framed() {
            viewer.look(viewer.camera.within(&frame));
        }
    }

    fn framed(&mut self) -> Option<(&mut Viewer, Frame)> {
        let subject = self
            .beside_viewed(0)
            .filter(|subject| !subject.is_video())?;
        let size = self.viewer.as_ref()?.size_of(subject);
        let (window, scale) = (self.window, self.scale);
        let viewer = self.viewer.as_mut()?;
        let frame = frame(viewer, size, window, scale);
        Some((viewer, frame))
    }
}

fn stage_width(viewer: &Viewer, width: f32) -> f32 {
    if viewer.has_info { width - INFO } else { width }
}

fn pixels_of(size: Size) -> [f32; 2] {
    [size.width, size.height].map(|side| f32::from(u16::try_from(side).unwrap_or(u16::MAX)))
}

fn frame(viewer: &Viewer, size: Option<Size>, window: (f32, f32), scale: f32) -> Frame {
    let view = [stage_width(viewer, window.0), window.1];
    let Some(size) = size.map(pixels_of) else {
        return Frame {
            view,
            image: view,
            closest: CLOSE_UP * 2.0,
        };
    };
    let image = fit(size, view);
    let whole = size[0] / (image[0] * scale).max(1.0);
    Frame {
        view,
        image,
        closest: (whole * LARGEST_PIXEL).max(CLOSE_UP * 2.0),
    }
}
