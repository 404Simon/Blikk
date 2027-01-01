use rune::tok::TextStyle;
use rune::{Color, oklch_mapped};

pub(crate) const CONTROL: f32 = 32.0;
pub(crate) const ICON: f32 = 17.0;
pub(crate) const SMALL_ICON: f32 = 14.0;
pub(crate) const RADIUS: f32 = 8.0;
pub(crate) const TILE_RADIUS: f32 = 4.0;
pub(crate) const DIALOG_RADIUS: f32 = 14.0;

pub(crate) const DISPLAY: TextStyle = figtree(30.0, 680.0, 36.0, -0.5);
pub(crate) const TITLE: TextStyle = figtree(20.0, 660.0, 26.0, -0.2);
pub(crate) const HEADING: TextStyle = figtree(15.0, 650.0, 20.0, -0.1);
pub(crate) const BODY: TextStyle = figtree(13.5, 400.0, 20.0, 0.0);
pub(crate) const BODY_STRONG: TextStyle = figtree(13.5, 560.0, 20.0, 0.0);
pub(crate) const SMALL: TextStyle = figtree(12.0, 400.0, 16.0, 0.0);
pub(crate) const SMALL_STRONG: TextStyle = figtree(12.0, 600.0, 16.0, 0.0);
pub(crate) const TINY_STRONG: TextStyle = figtree(10.5, 650.0, 14.0, 0.0);

const fn figtree(size: f32, weight: f32, line_height: f32, tracking: f32) -> TextStyle {
    let mut style = TextStyle::new(size, weight);
    style.line_height = line_height;
    style.tracking = tracking;
    style
}

pub(crate) const fn tabular(mut style: TextStyle) -> TextStyle {
    style.features = "'tnum' 1";
    style
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Palette {
    pub(crate) page: Color,
    pub(crate) side: Color,
    pub(crate) raised: Color,
    pub(crate) hover: Color,
    pub(crate) lifted: Color,
    pub(crate) popup: Color,
    pub(crate) line: Color,
    pub(crate) ink: Color,
    pub(crate) soft: Color,
    pub(crate) accent: Color,
    pub(crate) on_accent: Color,
    pub(crate) accent_text: Color,
    pub(crate) danger: Color,
    pub(crate) scrim: Color,
}

impl Palette {
    pub(crate) fn new(dark: bool) -> Self {
        let pick = |light: [f32; 3], night: [f32; 3]| {
            let [lightness, chroma, hue] = if dark { night } else { light };
            oklch_mapped(lightness, chroma, hue)
        };
        Self {
            page: pick([0.992, 0.001, 80.0], [0.165, 0.004, 285.0]),
            side: pick([0.965, 0.003, 80.0], [0.195, 0.005, 285.0]),
            raised: pick([0.94, 0.004, 80.0], [0.235, 0.006, 285.0]),
            hover: pick([0.93, 0.005, 80.0], [0.255, 0.007, 285.0]),
            lifted: pick([0.895, 0.006, 80.0], [0.305, 0.008, 285.0]),
            popup: pick([1.0, 0.0, 80.0], [0.23, 0.006, 285.0]),
            line: pick([0.905, 0.005, 80.0], [0.29, 0.007, 285.0]),
            ink: pick([0.21, 0.008, 285.0], [0.965, 0.003, 80.0]),
            soft: pick([0.47, 0.01, 285.0], [0.72, 0.008, 285.0]),
            accent: pick([0.53, 0.2, 277.0], [0.68, 0.16, 280.0]),
            on_accent: pick([0.99, 0.005, 277.0], [0.15, 0.04, 280.0]),
            accent_text: pick([0.5, 0.2, 277.0], [0.78, 0.12, 280.0]),
            danger: pick([0.5, 0.19, 22.0], [0.76, 0.14, 20.0]),
            scrim: Color::BLACK.alpha(if dark { 0.6 } else { 0.35 }),
        }
    }
}
