use blikk_core::import::{Device, Source};
use blikk_core::item::Drive;
use blikk_core::protocol::{Request, Response};
use rune::{El, Transition, Tx, col, row, text};

use crate::icons::Icon;
use crate::shell::MARGIN;
use crate::state::State;
use crate::theme::{self, DIALOG_RADIUS, ICON, Palette};
use crate::widgets::{Look, button, icon_button};

const WIDTH: f32 = 344.0;

impl State {
    pub(crate) fn set_new_drives(&mut self, drives: Vec<Drive>) {
        self.put_off
            .retain(|volume| drives.iter().any(|drive| drive.volume == *volume));
        self.new_drives = drives;
    }

    fn offered_drive(&self) -> Option<&Drive> {
        if self.viewer.is_some() || !self.selection.is_empty() {
            return None;
        }
        self.new_drives
            .iter()
            .find(|drive| !self.put_off.contains(&drive.volume))
    }

    fn add_drive(&mut self, volume: String) {
        self.ask(
            Request::OpenDrive {
                volume: volume.clone(),
            },
            |_, response, tx| {
                if let Response::DriveOpened(folder) = response {
                    Self::choose_library(tx, Some(folder));
                }
            },
        );
        self.put_off.insert(volume);
    }

    fn ignore_drive(&mut self, volume: String) {
        self.ask(
            Request::IgnoreDrive {
                volume: volume.clone(),
            },
            |_, _, _| {},
        );
        self.put_off.insert(volume);
    }
}

pub(crate) fn source_of(drive: &Drive) -> Source {
    Source {
        device: Device::Drive {
            volume: drive.volume.clone(),
        },
        name: drive.name.clone(),
    }
}

pub(crate) fn prompt(s: &State, p: &Palette) -> Option<El> {
    let drive = s.offered_drive()?;
    let [added, put_off, ignored] = [(); 3].map(|()| drive.volume.clone());
    let title = format!("“{}” is connected", drive.name);
    let heading = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(Icon::Drive.draw(ICON).color(p.accent))
        .child(
            text(title.as_str())
                .font(theme::HEADING)
                .color(p.ink)
                .truncate()
                .grow(1.0),
        )
        .child(
            icon_button(p.soft, "drive-later", Icon::Close, "Not now").on_press(
                move |s: &mut State| {
                    s.put_off.insert(put_off.clone());
                },
            ),
        );
    let source = source_of(drive);
    let can_import = !s.import_targets(&source.device).is_empty();
    let import = can_import.then(|| {
        button(p, "drive-import", "Import", Look::Primary)
            .on_press(move |s: &mut State, tx: &mut Tx| s.import_from(source.clone(), tx))
    });
    let (note, add) = if can_import {
        (
            "Copy its photos into your library, or add a folder on it that stays there.",
            Look::Quiet,
        )
    } else {
        (
            "Show its photos in Blikk. They stay on the drive.",
            Look::Primary,
        )
    };
    let choices = row()
        .flex_wrap()
        .gap(8.0)
        .children(import)
        .child(
            button(p, "drive-add", "Add a folder", add)
                .on_press(move |s: &mut State| s.add_drive(added.clone())),
        )
        .child(
            button(p, "drive-ignore", "Don’t ask again", Look::Quiet)
                .on_press(move |s: &mut State| s.ignore_drive(ignored.clone())),
        );
    Some(
        col()
            .key("drive")
            .role("group")
            .label(title)
            .pin(None, None, Some(MARGIN), Some(MARGIN))
            .w(WIDTH)
            .padding(14.0)
            .gap(10.0)
            .radius(DIALOG_RADIUS)
            .fill(p.popup)
            .border(1.0, p.line)
            .transition(Transition::offset(0.0, 12.0).combined(Transition::opacity()))
            .child(heading)
            .child(text(note).font(theme::BODY).color(p.soft).wrap())
            .child(choices),
    )
}
