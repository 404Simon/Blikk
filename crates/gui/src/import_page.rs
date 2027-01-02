use std::cmp::Reverse;

use blikk_core::import::{
    Device, Import, LeftOut, Shot, ShotId, ShotKind, ShotState, Source, Stage,
};
use blikk_core::item::LocalTime;
use blikk_core::protocol::Request;
use rune::{Align, Color, El, Transition, Tx, col, el, row, text};

use crate::days::moment_label;
use crate::dialogs::Dialog;
use crate::folder_dialog;
use crate::grid::{self, Tiled};
use crate::icons::Icon;
use crate::import_dialog;
use crate::importing::{icon_of, with_failed};
use crate::layout::Tile;
use crate::numbers::{bytes_label, share};
use crate::photos::sizes;
use crate::problems::words;
use crate::selection::Selection;
use crate::shell::{MARGIN, Scene, photos_width};
use crate::state::{Route, State};
use crate::texts::{number, say, say_count};
use crate::theme::{self, CONTROL, Palette, RADIUS, TILE_RADIUS};
use crate::viewer::Target;
use crate::widgets::{Look, busy_bar, button, icon_button, pressable, progress};

const TITLE: f32 = 60.0;
const ROOMY: f32 = 560.0;
const TOOLS: f32 = 44.0;
const NOTICE: f32 = 52.0;
const NOTICE_GAP: f32 = 12.0;
const NOTICE_LINE: f32 = 22.0;
const BAR: f32 = 240.0;
const KINDS_NAMED: usize = 4;

impl Tiled for Shot {
    type Id = ShotId;

    const KEY: &'static str = "shot-";

    fn id(&self) -> ShotId {
        self.id
    }

    fn number(id: ShotId) -> i64 {
        id.0.into()
    }

    fn taken(&self) -> LocalTime {
        self.taken
    }

    fn aspect(&self) -> f32 {
        1.0
    }

    fn shown(s: &State) -> &[Self] {
        &s.importing.shown
    }

    fn selection(s: &State) -> &Selection<ShotId> {
        &s.importing.selection
    }

    fn select(s: &mut State, act: impl FnOnce(&mut Selection<ShotId>, &[Self])) {
        act(&mut s.importing.selection, &s.importing.shown);
        let shown = s.importing.shown.iter();
        let fixed = shown.filter(|shot| !shot.state.can_be_copied());
        s.importing.selection.drop_all(fixed.map(|shot| shot.id));
    }

    fn can_be_selected(&self) -> bool {
        self.state.can_be_copied()
    }

    fn draw(&self, s: &State, p: &Palette, tile: Tile, height: f32) -> El {
        let id = self.id;
        let is_selected = s.importing.selection.contains(id);
        let can_be_copied = self.state.can_be_copied();
        let (note, badge) = match &self.state {
            ShotState::New => (None, None),
            ShotState::Known => (
                Some(say!("import.state_known").to_owned()),
                Some(Icon::Check),
            ),
            ShotState::Waiting => (
                Some(say!("import.state_waiting").to_owned()),
                Some(Icon::Clock),
            ),
            ShotState::Copied => (
                Some(say!("import.state_copied").to_owned()),
                Some(Icon::Check),
            ),
            ShotState::Failed(problem) => (Some(words(problem)), Some(Icon::Warning)),
        };
        let what = match self.kind {
            ShotKind::Photo => say!("kind.photo"),
            ShotKind::Live => say!("kind.with_clip"),
            ShotKind::Video => say!("kind.video"),
        };
        let label = [Some(what.to_owned()), Some(moment_label(self.taken)), note]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
        let face = grid::face(p, s.preview(id, height * s.scale), is_selected);
        let face = if matches!(self.state, ShotState::New | ShotState::Failed(_)) {
            face
        } else {
            face.opacity(0.45)
        };
        let kind = match self.kind {
            ShotKind::Photo => None,
            ShotKind::Live => Some(Icon::Live),
            ShotKind::Video => Some(Icon::Play),
        };
        let element = pressable(el().key(Self::key(id)), "checkbox", label)
            .checked(is_selected)
            .absolute(tile.left, 0.0)
            .size(tile.width, height)
            .radius(TILE_RADIUS)
            .hover_group()
            .child(face)
            .children(
                kind.map(|icon| grid::badge(icon, None).pin(None, Some(6.0), Some(6.0), None)),
            )
            .children(badge.map(|icon| {
                el().pin(Some(6.0), None, None, Some(6.0))
                    .size(22.0, 22.0)
                    .center()
                    .radius(11.0)
                    .fill(if icon == Icon::Warning {
                        p.danger
                    } else {
                        p.accent
                    })
                    .inert()
                    .child(icon.draw(12.0).color(p.on_accent))
            }))
            .child(
                icon_button(
                    Color::WHITE,
                    &format!("view-{}", id.0),
                    Icon::Eye,
                    say!("import.view"),
                )
                .help_keys([say!("key.enter")])
                .tab_index(-1)
                .pin(None, None, Some(4.0), Some(4.0))
                .fill(Color::BLACK.alpha(0.55))
                .hover_fill(Color::BLACK.alpha(0.8))
                .group_opacity(0.0, 1.0)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.open_viewer(Target::Shot(id), tx);
                }),
            );
        let element = match &self.state {
            ShotState::Failed(problem) => element.help(words(problem)),
            ShotState::New | ShotState::Known | ShotState::Waiting | ShotState::Copied => element,
        };
        if can_be_copied {
            element
                .child(grid::mark(s, p, self))
                .on_press(move |s: &mut State, tx: &mut Tx| grid::press::<Self>(s, id, tx))
        } else {
            element.aria_disabled(true)
        }
    }
}

enum Notice<'a> {
    Copying(&'a Import),
    LeftOver(u64),
    Done(&'a Import),
    LeftOut(Vec<String>),
}

impl Notice<'_> {
    fn height(&self) -> f32 {
        let more_lines = match self {
            Self::LeftOut(lines) => lines.iter().skip(1).map(|_| NOTICE_LINE).sum(),
            Self::Copying(_) | Self::LeftOver(_) | Self::Done(_) => 0.0,
        };
        NOTICE + more_lines
    }
}

fn notices(s: &State) -> Vec<Notice<'_>> {
    let Some(import) = &s.importing.import else {
        return Vec::new();
    };
    let copying = if import.copying.is_some() {
        Some(Notice::Copying(import))
    } else if import.left_over > 0 && import.stage == Stage::Ready {
        Some(Notice::LeftOver(import.left_over))
    } else if import.copied + import.failed > 0 {
        Some(Notice::Done(import))
    } else {
        None
    };
    let left_out = left_out_lines(&import.left_out);
    let left_out = (!left_out.is_empty()).then_some(Notice::LeftOut(left_out));
    copying.into_iter().chain(left_out).collect()
}

fn is_ready(s: &State) -> bool {
    s.importing.opening.is_none()
        && s.importing
            .import
            .as_ref()
            .is_some_and(|import| import.stage == Stage::Ready)
}

pub(crate) fn heading_height(s: &State) -> f32 {
    let tools = if is_ready(s) { TOOLS } else { 0.0 };
    let notices: f32 = notices(s)
        .iter()
        .map(|notice| notice.height() + NOTICE_GAP)
        .sum();
    TITLE + tools + notices
}

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
    } = scene;
    let Some(source) = s.importing.source() else {
        return el();
    };
    let heading = heading(s, p, source);
    let over = if is_ready(s) {
        s.importing
            .shown
            .is_empty()
            .then(|| nothing_left(s, p, source))
    } else {
        Some(before_ready(s, p, source))
    };
    grid::view::<Shot>(scene, heading)
        .children(over.map(|content| {
            col()
                .absolute(0.0, heading_height(s))
                .size(*width, (height - heading_height(s)).max(0.0))
                .center()
                .gap(6.0)
                .child(content)
        }))
        .children((!s.importing.selection.is_empty()).then(|| selection_bar(s, p)))
}

fn message(p: &Palette, icon: Icon, title: &str, note: &str) -> El {
    col()
        .items_center()
        .gap(6.0)
        .px(32.0)
        .role("status")
        .child(icon.draw(40.0).color(p.soft).mb(10.0))
        .child(
            text(title)
                .font(theme::HEADING)
                .color(p.ink)
                .wrap()
                .align(Align::Center),
        )
        .child(
            text(note)
                .font(theme::BODY)
                .color(p.soft)
                .wrap()
                .align(Align::Center),
        )
}

fn nothing_left(s: &State, p: &Palette, source: &Source) -> El {
    let name = &source.name;
    let is_waiting = s.importing.count(|state| *state == ShotState::Waiting) > 0;
    let import = s.importing.import.as_ref();
    let may_miss_photos = import.is_some_and(|import| import.left_out.may_miss_photos());
    let has_chosen = import.is_some_and(|import| !import.scanned.is_everything());
    if s.importing.shots.is_empty() && may_miss_photos {
        message(
            p,
            Icon::Warning,
            say!("import.nothing"),
            &say!("import.nothing_read", device = name),
        )
    } else if s.importing.shots.is_empty() && has_chosen {
        message(
            p,
            Icon::Import,
            say!("import.nothing"),
            &say!("import.nothing_chosen", device = name),
        )
        .children(
            folder_dialog::can_open(s)
                .then(|| folder_dialog::opener(p, "other-folders", false).mt(12.0)),
        )
    } else if s.importing.shots.is_empty() {
        message(
            p,
            Icon::Import,
            say!("import.nothing"),
            &say!("import.nothing_note", device = name),
        )
    } else if is_waiting {
        message(
            p,
            Icon::Import,
            say!("import.nothing_left"),
            &say!("import.nothing_left_note", device = name),
        )
    } else if may_miss_photos {
        message(
            p,
            Icon::Warning,
            say!("import.incomplete"),
            &say!("import.incomplete_note", device = name),
        )
    } else if has_chosen {
        message(
            p,
            Icon::Check,
            say!("import.nothing_new"),
            &say!("import.nothing_new_chosen", device = name),
        )
    } else if import.is_some_and(|import| !import.left_out.kinds.is_empty()) {
        message(
            p,
            Icon::Check,
            say!("import.nothing_new"),
            &say!("import.nothing_new_shown", device = name),
        )
    } else {
        message(
            p,
            Icon::Check,
            say!("import.nothing_new"),
            &say!("import.nothing_new_note", device = name),
        )
    }
}

fn bar(progress: El) -> El {
    el().w(BAR).mt(14.0).child(progress)
}

fn before_ready(s: &State, p: &Palette, source: &Source) -> El {
    let name = &source.name;
    let stage = s
        .importing
        .import
        .as_ref()
        .filter(|_| s.importing.opening.is_none())
        .map_or(&Stage::Connecting, |import| &import.stage);
    match stage {
        Stage::Connecting | Stage::Ready | Stage::Closed => {
            let title = say!("import.connecting", device = name);
            message(p, icon_of(source), &title, say!("import.moment"))
                .child(bar(busy_bar(p, &title)))
        }
        Stage::Locked => message(
            p,
            icon_of(source),
            &say!("import.unlock", device = name),
            match source.device {
                Device::Iphone { .. } => say!("import.unlock_iphone"),
                Device::Android { .. } | Device::Drive { .. } => {
                    say!("import.unlock_android")
                }
            },
        ),
        Stage::Silent => message(
            p,
            Icon::Warning,
            &say!("import.silent", device = name),
            match source.device {
                Device::Iphone { .. } => {
                    say!("import.silent_iphone")
                }
                Device::Android { .. } | Device::Drive { .. } => {
                    say!("import.silent_android")
                }
            },
        ),
        Stage::Listing { found } => {
            let title = say!("import.listing", device = name);
            let note = if *found > 0 {
                say!("import.found", count = number(*found))
            } else {
                say!("import.moment").to_owned()
            };
            message(p, icon_of(source), &title, &note).child(bar(busy_bar(p, &title)))
        }
        Stage::Comparing { done, total } => {
            let title = say!("import.comparing");
            let note = say!(
                "import.compared",
                done = number(*done),
                total = number(*total)
            );
            message(p, icon_of(source), title, &note).child(bar(progress(
                p,
                title,
                share(*done, *total),
            )))
        }
        Stage::Failed(problem) => {
            let again = source.clone();
            let mut sources = s.importing.sources.iter();
            let action = if sources.any(|other| other.device == source.device) {
                button(p, "try-again", say!("import.try_again"), Look::Primary)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.import_from(again.clone(), tx))
            } else {
                button(
                    p,
                    "connect-again",
                    say!("import.connect_again"),
                    Look::Primary,
                )
                .on_press(|s: &mut State, tx: &mut Tx| s.go_to(Route::Connect, tx))
            };
            message(p, Icon::Warning, say!("import.stopped"), &words(problem))
                .child(action.mt(12.0))
        }
    }
}

fn heading(s: &State, p: &Palette, source: &Source) -> El {
    let missing = s.importing.count(ShotState::can_be_copied);
    let waiting = s.importing.count(|state| *state == ShotState::Waiting);
    let title = row()
        .w_full()
        .h(TITLE)
        .items_center()
        .gap(4.0)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .items_baseline()
                .gap(12.0)
                .child(
                    text(say!("import.title", device = source.name))
                        .role("heading")
                        .font(theme::TITLE)
                        .color(p.ink)
                        .truncate(),
                )
                .children(is_ready(s).then(|| {
                    text(say!("import.missing", count = number(missing + waiting)))
                        .font(theme::tabular(theme::BODY))
                        .color(p.soft)
                })),
        )
        .children(
            folder_dialog::can_open(s)
                .then(|| folder_dialog::opener(p, "folders-open", photos_width(s) < ROOMY)),
        )
        .children(sizes(s, p));
    col()
        .w(photos_width(s))
        .h(heading_height(s))
        .child(title)
        .children(notices(s).iter().map(|notice| notice_view(s, p, notice)))
        .children(is_ready(s).then(|| tools(s, p, source, missing)))
}

fn tools(s: &State, p: &Palette, source: &Source, missing: usize) -> El {
    let known = s
        .importing
        .count(|state| matches!(state, ShotState::Known | ShotState::Copied));
    let has_known = s.importing.has_known;
    let all = (missing > 0).then(|| {
        let label = say_count!("import.all", missing);
        button(p, "import-all", &label, Look::Primary).on_press(|s: &mut State, tx: &mut Tx| {
            s.select_missing_shots();
            import_dialog::open(s, tx);
        })
    });
    let toggle = (known > 0).then(|| {
        let label = if has_known {
            say!("import.hide_known").to_owned()
        } else {
            say_count!("import.show_known", known)
        };
        button(p, "toggle-known", &label, Look::Quiet)
            .on_press(move |s: &mut State, tx: &mut Tx| s.show_known_shots(!has_known, tx))
    });
    let target = s.importing.import.as_ref().and_then(|import| {
        let library = s.library(import.library)?;
        let has_choice = s.import_targets(&source.device).len() > 1 && import.copying.is_none();
        let label = say!("import.into", library = library.name);
        Some(if has_choice {
            button(p, "choose-library", &label, Look::Quiet)
                .on_press(|s: &mut State| s.dialog = Some(Dialog::ChooseLibrary))
        } else {
            text(label).font(theme::BODY).color(p.soft).truncate()
        })
    });
    row()
        .key("import-tools")
        .w_full()
        .h(TOOLS)
        .pb(TOOLS - CONTROL)
        .gap(8.0)
        .items_center()
        .children(all)
        .children(toggle)
        .children(target)
}

fn left_out_lines(left_out: &LeftOut) -> Vec<String> {
    let mut kinds: Vec<_> = left_out.kinds.iter().collect();
    kinds.sort_by_key(|(_, count)| Reverse(**count));
    let (named, rest) = kinds.split_at(kinds.len().min(KINDS_NAMED));
    let mut parts: Vec<_> = named
        .iter()
        .map(|(kind, count)| {
            if kind.is_empty() {
                say!("import.not_shown_unnamed", count = number(**count))
            } else {
                format!("{} {kind}", number(**count))
            }
        })
        .collect();
    let rest: u64 = rest.iter().map(|(_, count)| **count).sum();
    if rest > 0 {
        parts.push(say!("import.not_shown_more", count = number(rest)));
    }
    let others = (!parts.is_empty()).then(|| say!("import.not_shown", kinds = parts.join(", ")));
    let unreadable = left_out.unreadable.first().map(|first| {
        let more = left_out.unreadable.len() - 1;
        let folder = first.display();
        if more > 0 {
            say!("import.unread_more", folder = folder, count = number(more))
        } else {
            say!("import.unread", folder = folder)
        }
    });
    let icloud = (left_out.only_in_icloud > 0)
        .then(|| say!("import.icloud", count = number(left_out.only_in_icloud)));
    icloud.into_iter().chain(unreadable).chain(others).collect()
}

fn notice_view(s: &State, p: &Palette, notice: &Notice) -> El {
    let key = if matches!(notice, Notice::LeftOut(_)) {
        "left-out-notice"
    } else {
        "import-notice"
    };
    let (lines, bar, actions) = match notice {
        Notice::Copying(import) => {
            let copying = import.copying.unwrap_or_default();
            let words = say!(
                "import.copying_progress",
                done = number(copying.done),
                total = number(copying.total),
                copied = bytes_label(copying.done_bytes),
                size = bytes_label(copying.total_bytes),
            );
            let bar = progress(
                p,
                say!("import.copying"),
                share(copying.done_bytes, copying.total_bytes),
            );
            let stop = button(p, "stop-copying", say!("import.stop"), Look::Quiet)
                .on_press(|s: &mut State| s.ask(Request::StopCopying, |_, _, _| {}));
            (vec![words], Some(bar), vec![stop])
        }
        Notice::LeftOver(left) => {
            let words = say_count!("import.left_over", *left);
            let forget = button(p, "forget-left-over", say!("import.discard"), Look::Quiet)
                .on_press(|s: &mut State| s.ask(Request::StopCopying, |_, _, _| {}));
            let resume = button(
                p,
                "continue-copying",
                say!("import.continue"),
                Look::Primary,
            )
            .on_press(|s: &mut State| s.ask(Request::ContinueCopying, |_, _, _| {}));
            (vec![words], None, vec![forget, resume])
        }
        Notice::Done(import) => {
            let library = import.library;
            let name = s.library(library).map_or("", |library| &library.name);
            let copied = say_count!("import.copied_to", import.copied, library = name);
            let words = with_failed(copied, import);
            let show = button(p, "show-copied", say!("import.show_copied"), Look::Quiet)
                .on_press(move |s: &mut State, tx: &mut Tx| s.go_to(Route::Library(library), tx));
            (vec![words], None, vec![show])
        }
        Notice::LeftOut(lines) => (lines.clone(), None, Vec::new()),
    };
    row()
        .key(key)
        .role("status")
        .w_full()
        .h(notice.height())
        .mb(NOTICE_GAP)
        .pl(14.0)
        .pr(10.0)
        .gap(8.0)
        .items_center()
        .radius(RADIUS)
        .fill(p.raised)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .pr(8.0)
                .children(lines.into_iter().map(|line| {
                    text(line.clone())
                        .font(theme::tabular(theme::BODY_STRONG))
                        .color(p.ink)
                        .truncate()
                        .help(line)
                }))
                .children(bar),
        )
        .children(actions)
}

fn selection_bar(s: &State, p: &Palette) -> El {
    let chosen = s.importing.shown.iter();
    let bytes = chosen
        .filter(|shot| s.importing.selection.contains(shot.id))
        .map(|shot| shot.bytes)
        .sum();
    row()
        .key("selection-bar")
        .pin(Some(0.0), None, Some(0.0), Some(MARGIN))
        .justify_center()
        .transition(Transition::offset(0.0, 16.0).combined(Transition::opacity()))
        .child(
            row()
                .role("toolbar")
                .label(say!("selection.title"))
                .h(CONTROL + 12.0)
                .px(6.0)
                .gap(8.0)
                .items_center()
                .radius(CONTROL / 2.0 + 6.0)
                .fill(p.popup)
                .border(1.0, p.line)
                .shadow(8.0, 32.0, Color::BLACK.alpha(0.25))
                .child(
                    icon_button(
                        p.ink,
                        "clear-selection",
                        Icon::Close,
                        say!("selection.clear"),
                    )
                    .help_keys(["Esc"])
                    .on_press(|s: &mut State| s.importing.selection.clear()),
                )
                .child(
                    text(say!(
                        "selection.count_and_size",
                        count = number(s.importing.selection.len()),
                        size = bytes_label(bytes)
                    ))
                    .role("status")
                    .font(theme::tabular(theme::BODY_STRONG))
                    .color(p.ink)
                    .pr(12.0),
                )
                .child(
                    button(p, "import-selected", say!("import.action"), Look::Primary)
                        .on_press(|s: &mut State, tx: &mut Tx| import_dialog::open(s, tx)),
                ),
        )
}
