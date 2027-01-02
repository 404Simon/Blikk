use std::mem;
use std::time::Duration;

use blikk_core::import::Shot;
use blikk_core::item::{Item, ItemId, Thumbnail};
use blikk_core::problem::Problem;
use blikk_core::protocol::Opened;
use rune::{
    Color, Cursor, Drag, El, MagnifyEvent, Phase, Player, PlayerState, PointerEvent, ScrollSpec,
    SurfaceFit, Transition, Tx, WheelEvent, col, el, row, text,
};

use super::{CLOSE_UP, INFO, Sound, Subject, Viewer, pixels_of, stage_width};
use crate::camera::fit;
use crate::days::{clock_label, moment_label};
use crate::dialogs;
use crate::grid::Tiled;
use crate::icons::Icon;
use crate::numbers::{bytes_label, narrow, share};
use crate::pictures::Picture;
use crate::problems::words;
use crate::state::State;
use crate::texts::say;
use crate::theme::{self, CONTROL, Palette};
use crate::widgets::{enabled, icon_button, pressable, progress};

const BAR: f32 = 56.0;
const STAGE: Color = Color::BLACK;
const INK: Color = Color::WHITE;
const WHEEL_STEP: f32 = 400.0;
const KNOB: f32 = 12.0;
const SLIDER: f32 = 24.0;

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
    let Some(subject) = s.beside_viewed(0) else {
        return root;
    };
    let opened = viewer.opened.get(&viewer.target);
    let stage = stage(
        s,
        viewer,
        subject,
        opened,
        stage_width(viewer, width),
        height,
    );
    let controls = viewer
        .controls_until
        .map(|_| controls(s, viewer, subject, stage_width(viewer, width)));
    let info = match subject {
        Subject::Item(item) if viewer.has_info => Some(
            info(item, opened.and_then(|opened| opened.as_ref().ok()), height)
                .absolute(width - INFO, 0.0),
        ),
        Subject::Item(_) | Subject::Shot(_) => None,
    };
    let arriving = viewer
        .arriving
        .filter(|_| opened.is_none())
        .map(|(done, total)| arriving(done, total));
    root.child(stage)
        .children(arriving)
        .children(controls)
        .children(info)
}

fn failure(
    s: &State,
    viewer: &Viewer,
    subject: Subject,
    opened: Option<&Result<Opened, Problem>>,
) -> Option<String> {
    let opened = match opened? {
        Ok(opened) => opened,
        Err(error) => return Some(words(error)),
    };
    if let Some(clip) = &viewer.clip
        && let PlayerState::Failed(_) = clip.player.state()
    {
        let has_no_codec = match subject {
            Subject::Item(item) => item.thumbnail == Thumbnail::MissingCodec,
            Subject::Shot(shot) => s.importing.has_no_codec_for(shot.id),
        };
        return Some(if has_no_codec {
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
    subject: Subject,
    opened: Option<&Result<Opened, Problem>>,
    width: f32,
    height: f32,
) -> El {
    let image = viewer.size_of(subject).map_or([width, height], |size| {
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
            Some(Ok(opened)) if !subject.is_video() => {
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
        let shown = detail.or_else(|| {
            let height = image[1] * s.scale;
            let small = match subject {
                Subject::Item(item) => pictures.thumbnail(item, height),
                Subject::Shot(shot) => s.preview(shot.id, height),
            };
            match small {
                Picture::Shown(image) => Some(image),
                Picture::Pending | Picture::Failed => None,
            }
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
        .label(moment_label(subject.taken()))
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
            el().key(match subject {
                Subject::Item(item) => format!("viewed-{}", item.id.0),
                Subject::Shot(shot) => format!("viewed-shot-{}", shot.id.0),
            })
            .size(image[0], image[1])
            .live_scale(&viewer.scale)
            .live_offset(&viewer.offset)
            .children(layers),
        )
        .children(failure(s, viewer, subject, opened).map(|error| problem(&error)))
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

fn arriving(done: u64, total: u64) -> El {
    row()
        .key("arriving")
        .pin(Some(0.0), None, Some(0.0), Some(BAR + 24.0))
        .justify_center()
        .inert()
        .child(
            col()
                .w(260.0)
                .px(16.0)
                .py(12.0)
                .gap(8.0)
                .radius(14.0)
                .fill(Color::BLACK.alpha(0.7))
                .child(
                    text(say!(
                        "viewer.arriving",
                        done = bytes_label(done),
                        total = bytes_label(total)
                    ))
                    .font(theme::tabular(theme::SMALL_STRONG))
                    .color(INK),
                )
                .child(progress(
                    &Palette::new(true),
                    say!("viewer.loading"),
                    share(done, total),
                )),
        )
}

fn pill(element: El, icon: Icon, label: &str, is_on: bool) -> El {
    let ink = if is_on { Color::BLACK } else { INK };
    element
        .h(26.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(16.0)
        .fill(if is_on { INK } else { INK.alpha(0.16) })
        .child(icon.draw(14.0).color(ink))
        .child(text(label).font(theme::TINY_STRONG).color(ink))
}

fn live_button(viewer: &Viewer) -> El {
    pill(
        pressable(row().key("play-live"), "button", say!("viewer.play_live")),
        Icon::Live,
        say!("viewer.live"),
        viewer.clip.is_some(),
    )
    .help(say!("viewer.play_live"))
    .help_keys([say!("key.space")])
    .on_press(|s: &mut State| {
        if let Some(viewer) = &mut s.viewer {
            viewer.toggle_playing();
        }
    })
}

fn select_button(s: &State, shot: &Shot) -> El {
    let id = shot.id;
    let is_selected = s.importing.selection.contains(id);
    let (icon, label) = if is_selected {
        (Icon::Check, say!("viewer.selected"))
    } else {
        (Icon::Plus, say!("viewer.select"))
    };
    pill(
        pressable(
            row().key("viewer-select"),
            "checkbox",
            say!("viewer.select"),
        ),
        icon,
        label,
        is_selected,
    )
    .checked(is_selected)
    .on_press(move |s: &mut State| s.importing.selection.toggle(id))
}

fn item_buttons(viewer: &Viewer, id: ItemId) -> [El; 2] {
    [
        icon_button(INK, "viewer-add", Icon::AlbumAdd, say!("albums.add"))
            .on_press(move |s: &mut State, tx: &mut Tx| dialogs::choose_album(s, vec![id], tx)),
        icon_button(INK, "viewer-info", Icon::Info, say!("viewer.information"))
            .help_keys(["I"])
            .expanded(viewer.has_info)
            .on_press(State::toggle_info),
    ]
}

fn top_bar(s: &State, viewer: &Viewer, subject: Subject, width: f32) -> El {
    let has_motion = viewer.motion().is_some();
    let buttons = match subject {
        Subject::Item(item) => item_buttons(viewer, item.id).to_vec(),
        Subject::Shot(shot) if shot.can_be_selected() => vec![select_button(s, shot)],
        Subject::Shot(_) => Vec::new(),
    };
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
            text(moment_label(subject.taken()))
                .font(theme::BODY_STRONG)
                .color(INK)
                .truncate()
                .pl(8.0)
                .grow(1.0),
        )
        .children(has_motion.then(|| live_button(viewer)))
        .children(buttons)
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

fn controls(s: &State, viewer: &Viewer, subject: Subject, width: f32) -> El {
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
        .map(|clip| player_bar(viewer, &clip.player, subject, width));
    el().key("controls")
        .absolute(0.0, 0.0)
        .size(width, s.window.1)
        .transition(Transition::opacity())
        .hover_passes_below()
        .child(top_bar(s, viewer, subject, width))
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

fn player_bar(viewer: &Viewer, player: &Player, subject: Subject, width: f32) -> El {
    let length = player
        .duration()
        .or_else(|| subject.seconds())
        .filter(|length| *length > 0.0);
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
    let shown = item.clone();
    let in_folder = crate::widgets::button(
        &p,
        "show-in-folder",
        say!("viewer.show_in_folder"),
        crate::widgets::Look::Quiet,
    )
    .self_start()
    .on_press(move |s: &mut State| s.show_in_folder(&shown));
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
        .child(in_folder)
}
