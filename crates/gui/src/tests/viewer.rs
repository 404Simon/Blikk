use std::path::Path;
use std::sync::Arc;

use blikk_core::item::{AlbumId, ItemId, Kind, Presence};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Event, Opened, Request, Response};
use rune::{Key, WheelEvent};

use super::bench::{Bench, USUAL, photos, snapshot};
use super::{usual, with_drive};
use crate::camera::Camera;
use crate::{MIN_SIZE, SIZE};

const MIDDLE: (f32, f32) = (SIZE.0 / 2.0, SIZE.1 / 2.0);

fn camera(bench: &Bench) -> Camera {
    bench.rt.state.viewer.as_ref().unwrap().camera
}

fn wheel(bench: &mut Bench, dy: f32) {
    let event = WheelEvent::new(0.0, dy).at(MIDDLE.0, MIDDLE.1);
    bench.rt.wheel_event(event);
    bench.settle();
}

fn viewing(photo: &str) -> Bench {
    let mut bench = usual(9, 3);
    bench.click(photo);
    bench
}

fn playing() -> Bench {
    playing_turned(0)
}

fn playing_turned(turn: u32) -> Bench {
    let mut items = photos(1, 1);
    items[0].kind = Kind::Video { milliseconds: 3000 };
    let mut bench = Bench::new(USUAL, snapshot(items));
    let file = bench.video(turn);
    bench.click("photo-1");
    bench.request();
    bench.answer(Ok(Response::Opened(opened(&file))));
    bench
}

fn opened(file: &Path) -> Opened {
    Opened {
        display: file.to_owned(),
        file: file.to_owned(),
        motion: None,
        bytes: 1000,
    }
}

fn is_muted(bench: &Bench) -> bool {
    let viewer = bench.rt.state.viewer.as_ref().unwrap();
    viewer.clip.as_ref().unwrap().player.muted()
}

#[test]
fn a_video_plays_on_its_own_and_pauses() {
    let mut bench = playing();
    assert!(bench.shows("0:00 / 0:03"));
    bench.wait_seconds(1.5);
    assert!(bench.shows("0:01 / 0:03"));

    bench.click("play");
    bench.wait_seconds(1.5);
    assert!(bench.shows("0:01 / 0:03"));
}

#[test]
fn a_video_filmed_upright_plays_upright() {
    for (turn, size) in [(0, (64, 48)), (90, (48, 64)), (270, (48, 64))] {
        let mut bench = playing_turned(turn);
        bench.wait_seconds(0.5);
        let viewer = bench.rt.state.viewer.as_ref().unwrap();
        let player = &viewer.clip.as_ref().unwrap().player;
        assert_eq!(player.natural_size(), Some(size), "{turn}");
    }
}

#[test]
fn the_controls_stay_while_a_slider_is_held() {
    let mut bench = playing();
    bench.click("play");
    let [x, y, width, height] = bench.element("volume").unwrap().rect;
    let y = y + height / 2.0;
    bench.rt.pointer_move(x + 10.0, y);
    bench.rt.pointer_down(x + 10.0, y);
    bench.rt.pointer_move(x + width / 2.0, y);
    bench.settle();

    bench.wait_seconds(8.0);
    assert!(bench.has("volume"));
    bench.rt.pointer_up(x + width / 2.0, y);
    bench.settle();
    bench.wait_seconds(8.0);
    assert!(!bench.has("volume"));
}

#[test]
fn sound_stays_off_for_the_next_video() {
    let mut bench = playing();
    assert!(!is_muted(&bench));
    bench.press(Key::Text("m".to_owned()));
    bench.press(Key::Escape);
    bench.click("photo-1");
    bench.request();
    let file = bench.video(0);
    bench.answer(Ok(Response::Opened(opened(&file))));

    assert!(is_muted(&bench));
}

#[test]
fn a_photo_that_is_gone_says_so() {
    let mut bench = usual(9, 3);
    bench.rt.state.equip(Arc::new(|| {}));
    bench.click("photo-4");
    assert_eq!(bench.answer_open(), ItemId(4));
    bench.wait_until("the error", |bench| bench.shows("The file cannot be read"));
}

#[test]
fn a_photo_is_opened_again_after_the_service_was_away() {
    let mut bench = usual(1, 1);
    bench.click("photo-1");
    bench.request();
    bench.answer(Err(Problem::NoService));
    assert!(bench.shows("The Blikk service is not running"));

    bench.tell(Event::Snapshot(Box::new(snapshot(photos(1, 1)))));
    assert!(!bench.shows("The Blikk service is not running"));
    assert_eq!(bench.answer_open(), ItemId(1));
}

#[test]
fn the_wheel_zooms_in_when_it_is_turned_away() {
    let mut bench = viewing("photo-4");

    wheel(&mut bench, 120.0);
    let closer = camera(&bench).zoom;
    assert!(closer > 1.0, "{closer}");

    wheel(&mut bench, -60.0);
    assert!((1.0..closer).contains(&camera(&bench).zoom));
}

#[test]
fn a_zoomed_photo_follows_the_pointer() {
    let mut bench = viewing("photo-4");
    bench.press(Key::Text("+".to_owned()));
    bench.press(Key::Text("+".to_owned()));
    let before = camera(&bench).offset;

    bench.rt.pointer_move(MIDDLE.0, MIDDLE.1);
    bench.rt.pointer_down(MIDDLE.0, MIDDLE.1);
    for step in [10.0, 20.0, 30.0, 40.0, 50.0] {
        bench
            .rt
            .pointer_move(MIDDLE.0 + step, MIDDLE.1 - step / 2.0);
        bench.settle();
    }
    bench.rt.pointer_up(MIDDLE.0 + 50.0, MIDDLE.1 - 25.0);
    bench.settle();

    let after = camera(&bench).offset;
    let moved = [after[0] - before[0], after[1] - before[1]];
    assert!((moved[0] - 50.0).abs() < 0.1, "{moved:?}");
    assert!((moved[1] + 25.0).abs() < 0.1, "{moved:?}");
}

#[test]
fn a_zoomed_photo_stays_in_view_when_its_space_changes() {
    let mut bench = viewing("photo-4");
    bench.press(Key::Text("+".to_owned()));
    bench.press(Key::Text("+".to_owned()));
    bench.rt.pointer_move(200.0, 200.0);
    bench.rt.pointer_down(200.0, 200.0);
    bench.rt.pointer_move(1300.0, 800.0);
    bench.rt.pointer_up(1300.0, 800.0);
    bench.settle();
    let before = camera(&bench).offset;

    bench.rt.set_viewport(MIN_SIZE, 1.0);
    bench.settle();
    let after = camera(&bench).offset;
    assert!(after[0] < before[0] && after[1] < before[1], "{after:?}");
}

#[test]
fn closing_shows_the_photo_that_was_looked_at_last() {
    let mut bench = usual(600, 7);
    bench.click("photo-1");
    for _ in 0..300 {
        bench.rt.update(|state, tx| {
            state.view_beside(1, tx);
        });
    }
    bench.settle();
    assert!(bench.has("viewed-301"));

    bench.press(Key::Escape);
    bench.settle();
    let photo = bench
        .element("photo-301")
        .expect("the photo is not in view");
    assert!(photo.focused);
    assert!(
        photo.rect[1] >= 0.0 && photo.rect[1] + photo.rect[3] <= SIZE.1,
        "{:?}",
        photo.rect
    );
}

#[test]
fn a_new_album_does_not_close_the_viewer() {
    let mut bench = viewing("photo-4");
    bench.click("viewer-add");
    bench.click("choose-new");
    bench.write("Lake");
    bench.press(Key::Enter);
    loop {
        if matches!(bench.request(), Request::CreateAlbum { .. }) {
            break;
        }
    }
    bench.answer(Ok(Response::AlbumCreated(AlbumId(7))));

    assert!(bench.has("viewed-4"));
    bench.press(Key::Right);
    assert!(bench.has("viewed-5"));
}

#[test]
fn a_photo_opens_again_after_its_drive_came_back() {
    let mut bench = Bench::new(USUAL, with_drive(Presence::Online));
    bench.click("photo-8");
    bench.tell(Event::Libraries(with_drive(Presence::Offline).libraries));
    assert!(!bench.has("viewer"));
    bench.tell(Event::Libraries(with_drive(Presence::Online).libraries));
    bench.waiting_requests();
    bench.click("photo-8");
    assert!(bench.has("viewed-8"));
    assert_eq!(bench.request(), Request::Open(ItemId(8)));
}

#[test]
fn space_presses_the_button_that_the_keyboard_is_on() {
    let mut bench = viewing("photo-4");
    while bench
        .rt
        .elements()
        .iter()
        .all(|element| !element.focused || element.key.as_deref() != Some("close-viewer"))
    {
        bench.press(Key::Tab);
    }
    bench.press(Key::Text(" ".to_owned()));
    assert!(!bench.has("viewer"));
}

#[test]
fn space_pauses_while_the_keyboard_is_on_a_slider() {
    let mut bench = playing();
    while bench
        .rt
        .elements()
        .iter()
        .all(|element| !element.focused || element.key.as_deref() != Some("seek"))
    {
        bench.press(Key::Tab);
    }
    bench.press(Key::Text(" ".to_owned()));

    let viewer = bench.rt.state.viewer.as_ref().unwrap();
    assert!(!viewer.clip.as_ref().unwrap().player.is_playing());
}
