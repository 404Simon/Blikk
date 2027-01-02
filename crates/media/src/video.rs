use std::path::Path;

use blikk_core::item::{LocalTime, Size};
use gstreamer::prelude::*;
use gstreamer::tags::DateTime;
use gstreamer::{
    Caps, ClockTime, CoreError, ElementFactory, MessageType, MessageView, Pipeline, SeekFlags,
    State,
};
use gstreamer_app::AppSink;
use image::RgbImage;

use crate::hdr::{self, Curve};
use crate::{Error, Known, Result, THUMBNAIL_EDGE, shrink, time};

const TIMEOUT: ClockTime = ClockTime::from_seconds(20);
const LATEST_POSTER: ClockTime = ClockTime::from_seconds(1);
const RGB: usize = 3;

pub(crate) fn inspect(path: &Path) -> Result<Known> {
    let player = Player::open(path)?;
    let (width, height) = player.frame()?.picture.dimensions();
    Ok(Known {
        size: Size { width, height },
        milliseconds: player
            .duration()
            .and_then(|duration| u32::try_from(duration.mseconds()).ok()),
        motion: None,
        taken: player.taken,
    })
}

pub(crate) fn poster(path: &Path) -> Result<RgbImage> {
    match early_frame(path) {
        Err(error) if !matches!(error, Error::MissingCodec) => first_frame(path),
        frame => frame,
    }
}

pub(crate) fn first_frame(path: &Path) -> Result<RgbImage> {
    Ok(Player::open(path)?.frame()?.small())
}

fn early_frame(path: &Path) -> Result<RgbImage> {
    let mut player = Player::open(path)?;
    if let Some(duration) = player.duration() {
        player.seek((duration / 3).min(LATEST_POSTER))?;
    }
    Ok(player.frame()?.small())
}

struct Frame {
    picture: RgbImage,
    curve: Option<Curve>,
}

impl Frame {
    fn small(&self) -> RgbImage {
        let mut picture = shrink(&self.picture, THUMBNAIL_EDGE);
        if let Some(curve) = self.curve {
            hdr::to_sdr(&mut picture, curve);
        }
        picture
    }
}

struct Player {
    pipeline: Pipeline,
    sink: AppSink,
    taken: Option<LocalTime>,
}

impl Player {
    fn open(path: &Path) -> Result<Self> {
        gstreamer::init().map_err(failed)?;
        let uri = gstreamer::glib::filename_to_uri(path, None).map_err(failed)?;
        let source = ElementFactory::make("uridecodebin")
            .property("uri", uri.as_str())
            .property("caps", Caps::builder("video/x-raw").any_features().build())
            .property("expose-all-streams", false)
            .build()
            .map_err(failed)?;
        let make = |name: &str| ElementFactory::make(name).build().map_err(failed);
        let convert = make("videoconvert")?;
        let flip = make("videoflip")?;
        flip.set_property_from_str("video-direction", "auto");
        let unify = make("videoconvert")?;
        let square = make("videoscale")?;
        let sink = AppSink::builder()
            .caps(
                &Caps::builder("video/x-raw")
                    .field("format", "RGB")
                    .field("pixel-aspect-ratio", gstreamer::Fraction::new(1, 1))
                    .build(),
            )
            .sync(false)
            .build();
        let pipeline = Pipeline::new();
        let chain = [&convert, &flip, &unify, &square, sink.upcast_ref()];
        pipeline.add(&source).map_err(failed)?;
        pipeline.add_many(chain).map_err(failed)?;
        gstreamer::Element::link_many(chain).map_err(failed)?;
        let entrance = convert
            .static_pad("sink")
            .ok_or_else(|| Error::Video("the converter has no input".to_owned()))?;
        source.connect_pad_added(move |source, pad| {
            if !entrance.is_linked()
                && let Err(error) = pad.link(&entrance)
            {
                gstreamer::element_error!(source, CoreError::Negotiation, ("{error}"));
            }
        });
        let mut player = Self {
            pipeline,
            sink,
            taken: None,
        };
        player.pipeline.set_state(State::Paused).map_err(failed)?;
        player.wait()?;
        Ok(player)
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the bus is filtered to four kinds of messages"
    )]
    fn wait(&mut self) -> Result<()> {
        let bus = self
            .pipeline
            .bus()
            .ok_or_else(|| Error::Video("the pipeline has no bus".to_owned()))?;
        let kinds = [
            MessageType::Tag,
            MessageType::AsyncDone,
            MessageType::Error,
            MessageType::Eos,
        ];
        loop {
            let message = bus
                .timed_pop_filtered(TIMEOUT, &kinds)
                .ok_or_else(|| Error::Video("the video took too long to open".to_owned()))?;
            match message.view() {
                MessageView::Error(error) if error.error().matches(CoreError::MissingPlugin) => {
                    return Err(Error::MissingCodec);
                }
                MessageView::Error(error) => return Err(Error::Video(error.error().to_string())),
                MessageView::Tag(tag) => {
                    if let Some(taken) = tag.tags().get::<DateTime>() {
                        self.taken = self.taken.or_else(|| time::filmed(&taken.get()));
                    }
                }
                MessageView::AsyncDone(_) => return Ok(()),
                _ => return Err(Error::NoPicture),
            }
        }
    }

    fn duration(&self) -> Option<ClockTime> {
        self.pipeline.query_duration()
    }

    fn seek(&mut self, position: ClockTime) -> Result<()> {
        self.pipeline
            .seek_simple(SeekFlags::FLUSH | SeekFlags::KEY_UNIT, position)
            .map_err(failed)?;
        self.wait()
    }

    fn frame(&self) -> Result<Frame> {
        let sample = self
            .sink
            .try_pull_preroll(TIMEOUT)
            .ok_or(Error::NoPicture)?;
        let layout = sample.caps().and_then(|caps| caps.structure(0));
        let side = |name| {
            layout
                .and_then(|layout| layout.get::<i32>(name).ok())
                .and_then(|side| u32::try_from(side).ok())
                .ok_or(Error::NoPicture)
        };
        let (width, height) = (side("width")?, side("height")?);
        let buffer = sample.buffer().ok_or(Error::NoPicture)?;
        let map = buffer.map_readable().map_err(failed)?;
        let line = usize::try_from(width).unwrap_or_default() * RGB;
        let stride = line.next_multiple_of(4);
        let mut pixels = Vec::with_capacity(map.len());
        for row in map.chunks(stride) {
            pixels.extend(row.get(..line).ok_or(Error::NoPicture)?);
        }
        let colorimetry = layout.and_then(|layout| layout.get::<&str>("colorimetry").ok());
        Ok(Frame {
            picture: RgbImage::from_raw(width, height, pixels).ok_or(Error::NoPicture)?,
            curve: colorimetry.and_then(Curve::of),
        })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Err(error) = self.pipeline.set_state(State::Null) {
            gstreamer::warning!(gstreamer::CAT_DEFAULT, "could not stop: {error}");
        }
    }
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Video(error.to_string())
}
