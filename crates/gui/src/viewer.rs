use std::collections::HashMap;
use std::mem;
use std::path::Path;
use std::time::Duration;

use blikk_core::item::{Item, ItemId, Kind, Size, Thumbnail};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Opened, Request, Response};
use rune::{
    Color, Cursor, Drag, El, Live, MagnifyEvent, Phase, Player, PlayerState, PointerEvent,
    ScrollSpec, SurfaceFit, Transition, Tx, Waker, WheelEvent, col, el, row, text,
};

use crate::camera::{Camera, Frame, fit};
use crate::days::{clock_label, moment_label};
use crate::dialogs;
use crate::icons::Icon;
use crate::numbers::{bytes_label, narrow};
use crate::pictures::Picture;
use crate::problems::words;
use crate::state::State;
use crate::texts::say;
use crate::theme::{self, CONTROL, Palette};
use crate::widgets::{enabled, icon_button, pressable};

const INFO: f32 = 280.0;
const BAR: f32 = 56.0;
const STAGE: Color = Color::BLACK;
const INK: Color = Color::WHITE;
const REST_SECONDS: f64 = 3.0;
const TICK: Duration = Duration::from_millis(200);
const CLOSE_UP: f32 = 2.5;
const LARGEST_PIXEL: f32 = 4.0;
const WHEEL_STEP: f32 = 400.0;
const SEEK_STEP: f64 = 5.0;
const KNOB: f32 = 12.0;
const SLIDER: f32 = 24.0;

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
    pub(crate) item: ItemId,
    opened: HashMap<ItemId, Result<Opened, Problem>>,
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
    fn new(item: ItemId, sound: Sound, waker: Option<Waker>, clock: f64) -> Self {
        Self {
            item,
            opened: HashMap::new(),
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

    fn look(&mut self, camera: Camera) {
        self.camera = camera;
        self.scale.set(camera.zoom);
        self.offset.set(camera.offset);
    }

    fn leave_item(&mut self) {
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
                tracing::warn!("could not play item {}: {error}", self.item.0);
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
        let motion = self
            .opened
            .get(&self.item)
            .and_then(|opened| opened.as_ref().ok())
            .and_then(|opened| opened.motion.clone());
        if let Some(motion) = motion {
            self.start(&motion, true);
        }
    }
}

impl State {
    pub(crate) fn open_viewer(&mut self, item: ItemId, tx: &mut Tx) {
        self.viewer = Some(Viewer::new(
            item,
            self.sound,
            self.waker.clone(),
            tx.clock(),
        ));
        tx.wake_after(Duration::from_secs_f64(REST_SECONDS));
        self.load_viewed(tx);
    }

    pub(crate) fn close_viewer(&mut self, tx: &mut Tx) {
        if let Some(viewer) = self.viewer.take() {
            if let Some(pictures) = &self.pictures {
                pictures.forget_photos();
            }
            self.sound = viewer.sound;
            tx.set_full_screen(false);
            self.reveal(viewer.item, tx);
        }
    }

    pub(crate) fn view_beside(&mut self, step: isize, tx: &mut Tx) -> bool {
        let next = self.beside_viewed(step).map(|item| item.id);
        let Some((viewer, next)) = self.viewer.as_mut().zip(next) else {
            return false;
        };
        viewer.leave_item();
        viewer.item = next;
        tx.instant();
        self.load_viewed(tx);
        true
    }

    fn beside_viewed(&self, step: isize) -> Option<&Item> {
        let index = self.position(self.viewer.as_ref()?.item)?;
        self.shown.get(index.checked_add_signed(step)?)
    }

    pub(crate) fn view_again(&mut self, tx: &Tx) {
        if let Some(viewer) = &mut self.viewer {
            viewer.opened.retain(|_, opened| opened.is_ok());
        }
        self.load_viewed(tx);
    }

    fn load_viewed(&mut self, tx: &Tx) {
        let near = [0, 1, -1].map(|step| self.beside_viewed(step).map(|item| item.id));
        if let Some(viewer) = &mut self.viewer {
            viewer.opened.retain(|item, _| near.contains(&Some(*item)));
        }
        let pixels = [self.window.0, self.window.1].map(|side| side * tx.scale());
        for id in near.into_iter().flatten() {
            let viewer = self.viewer.as_ref();
            if let Some(known) = viewer.and_then(|viewer| viewer.opened.get(&id)) {
                let known = known.clone();
                let handle = move |s: &mut Self, _: &mut Tx| s.opened(id, known, pixels);
                self.link.later(handle);
                continue;
            }
            self.link
                .send(Request::Open(id), move |s, answer, _| match answer {
                    Ok(Response::Opened(opened)) => s.opened(id, Ok(opened), pixels),
                    Ok(_) => {}
                    Err(error) => s.opened(id, Err(error), pixels),
                });
        }
    }

    fn opened(&mut self, item: ItemId, opened: Result<Opened, Problem>, pixels: [f32; 2]) {
        let is_video = self
            .position(item)
            .and_then(|index| self.shown.get(index))
            .is_some_and(|item| matches!(item.kind, Kind::Video { .. }));
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if let Ok(opened) = &opened {
            if !is_video {
                if let Some(pictures) = &self.pictures {
                    pictures.fitted(&opened.display, pixels);
                }
            } else if viewer.item == item && viewer.clip.is_none() {
                viewer.start(&opened.file, false);
            }
        }
        viewer.opened.insert(item, opened);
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
        if let Some(viewer) = &mut self.viewer {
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
        let item = self.beside_viewed(0)?;
        let (kind, size) = (item.kind, item.size);
        let (window, scale) = (self.window, self.scale);
        let viewer = self.viewer.as_mut()?;
        if matches!(kind, Kind::Video { .. }) {
            return None;
        }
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

pub(crate) fn view(s: &State, viewer: &Viewer, width: f32, height: f32) -> El {
    let root = el()
        .key("viewer")
        .role("dialog")
        .label(say!("viewer.title"))
        .absolute(0.0, 0.0)
        .size(width, height)
        .fill(STAGE)
        .transition(Transition::opacity())
        .on_pointer_move_local(|s: &mut State, _: PointerEvent, tx: &mut Tx| {
            let appeared = s
                .viewer
                .as_mut()
                .is_some_and(|viewer| viewer.show_controls(tx));
            if !appeared {
                tx.live_only();
            }
        });
    let Some(item) = s.beside_viewed(0) else {
        return root;
    };
    let opened = viewer.opened.get(&item.id);
    let stage = stage(s, viewer, item, opened, stage_width(viewer, width), height);
    let controls = viewer
        .controls_until
        .map(|_| controls(s, viewer, item, stage_width(viewer, width)));
    let info = viewer.has_info.then(|| {
        info(item, opened.and_then(|opened| opened.as_ref().ok()), height)
            .absolute(width - INFO, 0.0)
    });
    root.child(stage).children(controls).children(info)
}

fn failure(
    s: &State,
    viewer: &Viewer,
    item: &Item,
    opened: Option<&Result<Opened, Problem>>,
) -> Option<String> {
    let opened = match opened? {
        Ok(opened) => opened,
        Err(error) => return Some(words(error)),
    };
    if let Some(clip) = &viewer.clip
        && let PlayerState::Failed(_) = clip.player.state()
    {
        return Some(if item.thumbnail == Thumbnail::MissingCodec {
            words(&Problem::MissingCodec)
        } else {
            say!("problem.video").to_owned()
        });
    }
    let is_unreadable = s.pictures.as_ref()?.is_unreadable(&opened.display);
    is_unreadable.then(|| words(&Problem::Unreadable))
}

fn stage(
    s: &State,
    viewer: &Viewer,
    item: &Item,
    opened: Option<&Result<Opened, Problem>>,
    width: f32,
    height: f32,
) -> El {
    let image = item.size.map_or([width, height], |size| {
        fit(pixels_of(size), [width, height])
    });
    let layer = || {
        el().absolute(0.0, 0.0)
            .size(image[0], image[1])
            .inert()
            .a11y_hidden()
    };
    let mut layers = Vec::new();
    if let Some(pictures) = &s.pictures {
        let detail = match opened {
            Some(Ok(opened)) if !matches!(item.kind, Kind::Video { .. }) => {
                let pixels = [s.window.0, s.window.1].map(|side| side * s.scale);
                let whole = viewer
                    .needs_detail
                    .then(|| pictures.whole(&opened.display))
                    .flatten();
                let fitted = pictures.fitted(&opened.display, pixels);
                whole.or(fitted)
            }
            _ => None,
        };
        let shown = detail.or_else(|| match pictures.thumbnail(item, image[1] * s.scale) {
            Picture::Shown(image) => Some(image),
            Picture::Pending | Picture::Failed => None,
        });
        layers.extend(shown.map(|image| layer().pixels_fit(image.pixels(), SurfaceFit::Fit)));
    }
    if let Some(clip) = &viewer.clip
        && !matches!(clip.player.state(), PlayerState::Failed(_))
    {
        layers.push(layer().video(&clip.player, SurfaceFit::Fit));
    }
    let is_zoomed = viewer.camera.is_zoomed();
    el().key("stage")
        .role("image")
        .label(moment_label(item.taken))
        .absolute(0.0, 0.0)
        .size(width, height)
        .center()
        .clip_soft(0.0)
        .cursor(if is_zoomed {
            Cursor::Grab
        } else {
            Cursor::Default
        })
        .on_wheel(move |s: &mut State, wheel: WheelEvent, tx: &mut Tx| {
            let at = [wheel.x - width / 2.0, wheel.y - height / 2.0];
            let factor = (wheel.dy / WHEEL_STEP).exp();
            s.zoom(|camera, frame| camera.zoom_by(factor, at, frame), tx);
            true
        })
        .on_magnify(move |s: &mut State, pinch: MagnifyEvent, tx: &mut Tx| {
            let at = [pinch.x - width / 2.0, pinch.y - height / 2.0];
            s.zoom(
                |camera, frame| camera.zoom_by(1.0 + pinch.delta, at, frame),
                tx,
            );
            true
        })
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            let Some(viewer) = &mut s.viewer else {
                return;
            };
            let travel = [drag.dx, drag.dy];
            let [x, y] = mem::replace(&mut viewer.dragged, travel);
            if drag.phase == Phase::Down && drag.clicks == 2 {
                let at = [drag.x - width / 2.0, drag.y - height / 2.0];
                s.zoom(
                    |camera, frame| {
                        let zoom = if camera.is_zoomed() { 1.0 } else { CLOSE_UP };
                        camera.zoom_to(zoom, at, frame)
                    },
                    tx,
                );
            } else if drag.phase == Phase::Move {
                let by = [drag.dx - x, drag.dy - y];
                s.zoom(|camera, frame| camera.pan(by, frame), tx);
            }
        })
        .child(
            el().key(format!("viewed-{}", item.id.0))
                .size(image[0], image[1])
                .live_scale(&viewer.scale)
                .live_offset(&viewer.offset)
                .children(layers),
        )
        .children(failure(s, viewer, item, opened).map(|error| problem(&error)))
}

fn problem(message: &str) -> El {
    col()
        .role("alert")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .gap(12.0)
        .child(Icon::Unreadable.draw(36.0).color(INK.alpha(0.7)))
        .child(
            text(message)
                .font(theme::BODY_STRONG)
                .color(INK)
                .wrap()
                .max_w(480.0),
        )
}

fn top_bar(viewer: &Viewer, item: &Item, width: f32) -> El {
    let id = item.id;
    let live = (item.kind == Kind::Live).then(|| {
        let is_playing = viewer.clip.is_some();
        let ink = if is_playing { Color::BLACK } else { INK };
        pressable(row().key("play-live"), "button", say!("viewer.play_live"))
            .help(say!("viewer.play_live"))
            .help_keys([say!("key.space")])
            .h(26.0)
            .px(10.0)
            .gap(6.0)
            .items_center()
            .radius(16.0)
            .fill(if is_playing { INK } else { INK.alpha(0.16) })
            .child(Icon::Live.draw(14.0).color(ink))
            .child(
                text(say!("viewer.live"))
                    .font(theme::TINY_STRONG)
                    .color(ink),
            )
            .on_press(|s: &mut State| {
                if let Some(viewer) = &mut s.viewer {
                    viewer.toggle_playing();
                }
            })
    });
    row()
        .absolute(0.0, 0.0)
        .w(width)
        .h(BAR)
        .px(12.0)
        .gap(6.0)
        .items_center()
        .gradient(Color::BLACK.alpha(0.6), Color::BLACK.alpha(0.0))
        .child(
            icon_button(INK, "close-viewer", Icon::Back, say!("viewer.back"))
                .help_keys(["Esc"])
                .on_press(|s: &mut State, tx: &mut Tx| s.close_viewer(tx)),
        )
        .child(
            text(moment_label(item.taken))
                .font(theme::BODY_STRONG)
                .color(INK)
                .truncate()
                .pl(8.0)
                .grow(1.0),
        )
        .children(live)
        .child(
            icon_button(INK, "viewer-add", Icon::AlbumAdd, say!("albums.add"))
                .on_press(move |s: &mut State, tx: &mut Tx| dialogs::choose_album(s, vec![id], tx)),
        )
        .child(
            icon_button(INK, "viewer-info", Icon::Info, say!("viewer.information"))
                .help_keys(["I"])
                .expanded(viewer.has_info)
                .on_press(State::toggle_info),
        )
        .child(
            icon_button(
                INK,
                "viewer-full-screen",
                Icon::FullScreen,
                say!("viewer.full_screen"),
            )
            .help_keys(["F"])
            .on_press(|_: &mut State, tx: &mut Tx| tx.toggle_full_screen()),
        )
}

fn controls(s: &State, viewer: &Viewer, item: &Item, width: f32) -> El {
    let arrow = |key, icon, label, step, left, right| {
        enabled(
            icon_button(INK, key, icon, label).fill(Color::BLACK.alpha(0.35)),
            s.beside_viewed(step).is_some(),
        )
        .pin(left, Some((s.window.1 - CONTROL) / 2.0), right, None)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.view_beside(step, tx);
        })
    };
    let clip = viewer
        .clip
        .as_ref()
        .filter(|clip| !clip.is_motion)
        .map(|clip| player_bar(viewer, &clip.player, item.kind, width));
    el().key("controls")
        .absolute(0.0, 0.0)
        .size(width, s.window.1)
        .transition(Transition::opacity())
        .hover_passes_below()
        .child(top_bar(viewer, item, width))
        .child(arrow(
            "previous",
            Icon::ChevronLeft,
            say!("viewer.newer"),
            -1,
            Some(16.0),
            None,
        ))
        .child(arrow(
            "next",
            Icon::ChevronRight,
            say!("viewer.older"),
            1,
            None,
            Some(16.0),
        ))
        .children(clip)
}

fn player_bar(viewer: &Viewer, player: &Player, kind: Kind, width: f32) -> El {
    let known = match kind {
        Kind::Video { milliseconds } => Some(f64::from(milliseconds) / 1000.0),
        Kind::Photo | Kind::Live => None,
    };
    let length = player.duration().or(known).filter(|length| *length > 0.0);
    let time = viewer.seeking.unwrap_or_else(|| player.time());
    let share = length.map_or(0.0, |length| narrow((time / length).clamp(0.0, 1.0)));
    let (icon, label) = if player.is_playing() {
        (Icon::Pause, say!("viewer.pause"))
    } else {
        (Icon::Play, say!("viewer.play"))
    };
    let (sound, sound_label) = if viewer.sound.is_muted {
        (Icon::Mute, say!("viewer.unmute"))
    } else {
        (Icon::Volume, say!("viewer.mute"))
    };
    let clock = |seconds: f64| {
        clock_label(
            Duration::try_from_secs_f64(seconds)
                .map_or(0, |time| i64::try_from(time.as_secs()).unwrap_or_default()),
        )
    };
    let times = format!("{} / {}", clock(time), clock(length.unwrap_or(0.0)));
    row()
        .pin(Some(0.0), None, None, Some(0.0))
        .w(width)
        .h(BAR + 8.0)
        .px(12.0)
        .gap(10.0)
        .items_center()
        .gradient(Color::BLACK.alpha(0.0), Color::BLACK.alpha(0.7))
        .child(
            icon_button(INK, "play", icon, label)
                .help_keys([say!("key.space")])
                .on_press(|s: &mut State| {
                    if let Some(viewer) = &mut s.viewer {
                        viewer.toggle_playing();
                    }
                }),
        )
        .child(
            slider("seek", say!("viewer.position"), share)
                .grow(1.0)
                .a11y_value(times.clone())
                .on_step(|s: &mut State, steps, _| {
                    if let Some(viewer) = &s.viewer {
                        viewer.seek_by(f64::from(steps));
                    }
                })
                .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| seek(s, drag, tx)),
        )
        .child(
            text(times)
                .font(theme::tabular(theme::SMALL_STRONG))
                .color(INK),
        )
        .child(
            icon_button(INK, "sound", sound, sound_label)
                .help_keys(["M"])
                .on_press(|s: &mut State| {
                    if let Some(viewer) = &mut s.viewer {
                        viewer.toggle_sound();
                    }
                }),
        )
        .child(
            slider("volume", say!("viewer.volume"), viewer.sound.volume)
                .w(96.0)
                .on_step(|s: &mut State, steps, _| {
                    let step = if steps > 0 { 0.1 } else { -0.1 };
                    set_volume(s, |volume| volume + step);
                })
                .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
                    let share = share_at(drag);
                    if let Some(viewer) = &mut s.viewer {
                        viewer.hold(drag.phase, tx);
                    }
                    set_volume(s, |_| share);
                }),
        )
}

fn share_at(drag: &Drag) -> f32 {
    ((drag.x - KNOB / 2.0) / (drag.w - KNOB).max(1.0)).clamp(0.0, 1.0)
}

fn seek(s: &mut State, drag: &Drag, tx: &mut Tx) {
    let Some(viewer) = &mut s.viewer else {
        return;
    };
    viewer.hold(drag.phase, tx);
    let Some(clip) = &viewer.clip else {
        return;
    };
    let Some(length) = clip.player.duration() else {
        return;
    };
    let to = f64::from(share_at(drag)) * length;
    if drag.phase == Phase::Up {
        viewer.seeking = None;
        clip.player.seek(to);
    } else {
        viewer.seeking = Some(to);
        clip.player.seek_fast(to);
    }
}

fn set_volume(s: &mut State, change: impl FnOnce(f32) -> f32) {
    let Some(viewer) = &mut s.viewer else {
        return;
    };
    let volume = change(viewer.sound.volume).clamp(0.0, 1.0);
    viewer.set_sound(Sound {
        volume,
        is_muted: volume == 0.0,
    });
}

fn slider(key: &str, label: &str, share: f32) -> El {
    let line = |color: Color| el().h(4.0).radius(2.0).fill(color);
    row()
        .key(key)
        .role("slider")
        .label(label)
        .range_value(share.into(), 0.0, 1.0)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(SLIDER)
        .items_center()
        .child(line(INK).grow(share.max(0.0001)))
        .child(el().size(KNOB, KNOB).radius(KNOB / 2.0).fill(INK))
        .child(line(INK.alpha(0.3)).grow((1.0 - share).max(0.0001)))
}

fn info(item: &Item, opened: Option<&Opened>, height: f32) -> El {
    let p = Palette::new(true);
    let fact = |label: &str, value: String| {
        col()
            .w_full()
            .gap(2.0)
            .child(text(label).font(theme::SMALL).color(p.soft))
            .child(
                text(value)
                    .font(theme::BODY)
                    .color(p.ink)
                    .wrap()
                    .selectable(true),
            )
    };
    let size = item.size.map(|size| {
        fact(
            say!("viewer.size"),
            format!("{} × {}", size.width, size.height),
        )
    });
    let file = opened.map(|opened| {
        let folder = opened.file.parent().unwrap_or(&opened.file);
        let name = opened.file.file_name().unwrap_or_default();
        let path = opened.file.clone();
        [
            fact(say!("viewer.file"), name.to_string_lossy().into_owned()),
            fact(say!("viewer.folder"), folder.display().to_string()),
            fact(say!("viewer.storage"), bytes_label(opened.bytes)),
            crate::widgets::button(
                &p,
                "reveal",
                say!("viewer.reveal"),
                crate::widgets::Look::Quiet,
            )
            .self_start()
            .on_press(move |s: &mut State, tx: &mut Tx| s.show_in_files(&path, tx)),
        ]
    });
    col()
        .key("info")
        .role("complementary")
        .label(say!("viewer.information"))
        .size(INFO, height)
        .padding(18.0)
        .gap(14.0)
        .fill(p.side)
        .scroll(ScrollSpec::default())
        .child(
            text(say!("viewer.information"))
                .role("heading")
                .font(theme::HEADING)
                .color(p.ink),
        )
        .child(fact(say!("viewer.taken"), moment_label(item.taken)))
        .children(size)
        .children(file.into_iter().flatten())
}
