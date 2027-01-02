use std::array;

use gstreamer_video::{VideoColorimetry, VideoTransferFunction};
use image::{Rgb, RgbImage};

const WHITE: f32 = 203.0;
const PEAK: f32 = 1_000.0;
const PQ_PEAK: f32 = 10_000.0;
const PQ: [f32; 5] = [0.159_301_76, 78.843_75, 0.835_937_5, 18.851_563, 18.687_5];
const HLG: [f32; 3] = [0.178_832_77, 0.284_668_92, 0.559_910_7];
const HLG_GAMMA: f32 = 1.2;
const LUMINANCE: [f32; 3] = [0.2627, 0.6780, 0.0593];
const TO_SRGB: [[f32; 3]; 3] = [
    [1.660_491, -0.587_641_1, -0.072_849_86],
    [-0.124_550_48, 1.132_9, -0.008_349_422],
    [-0.018_150_764, -0.100_578_9, 1.118_729_7],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Curve {
    Hlg,
    Pq,
}

impl Curve {
    pub(crate) fn of(colorimetry: &str) -> Option<Self> {
        let colorimetry: VideoColorimetry = colorimetry.parse().ok()?;
        let transfer = colorimetry.transfer();
        if transfer == VideoTransferFunction::AribStdB67 {
            Some(Self::Hlg)
        } else if transfer == VideoTransferFunction::Smpte2084 {
            Some(Self::Pq)
        } else {
            None
        }
    }

    fn light(self, signal: f32) -> f32 {
        match self {
            Self::Hlg => {
                let [a, b, c] = HLG;
                if signal <= 0.5 {
                    signal * signal / 3.0
                } else {
                    (((signal - c) / a).exp() + b) / 12.0
                }
            }
            Self::Pq => pq_light(signal),
        }
    }

    fn shown(self, light: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Hlg => {
                let gain = PEAK * dot(LUMINANCE, light).powf(HLG_GAMMA - 1.0);
                light.map(|light| light * gain)
            }
            Self::Pq => light,
        }
    }
}

pub(crate) fn to_sdr(picture: &mut RgbImage, curve: Curve) {
    let lights: [f32; 256] = array::from_fn(|index| {
        let signal = u8::try_from(index).unwrap_or(u8::MAX);
        curve.light(f32::from(signal) / 255.0)
    });
    for Rgb(pixel) in picture.pixels_mut() {
        let light = pixel.map(|signal| lights.get(usize::from(signal)).copied().unwrap_or(1.0));
        let shown = curve.shown(light);
        let brightest = shown.into_iter().fold(0.0, f32::max);
        if brightest <= 0.0 {
            *pixel = [0; 3];
            continue;
        }
        let gain = compress(brightest) / brightest / WHITE;
        let shown = shown.map(|light| light * gain);
        *pixel = TO_SRGB.map(|weights| encode(dot(weights, shown)));
    }
}

fn compress(light: f32) -> f32 {
    let source = pq_signal(PEAK);
    let most = pq_signal(WHITE) / source;
    let signal = (pq_signal(light) / source).min(1.0);
    let knee = 1.5_f32.mul_add(most, -0.5);
    if signal <= knee {
        return light;
    }
    let along = (signal - knee) / (1.0 - knee);
    let [squared, cubed] = [along.powi(2), along.powi(3)];
    let signal = (2.0 * cubed - 3.0 * squared + 1.0) * knee
        + (cubed - 2.0 * squared + along) * (1.0 - knee)
        + (3.0 * squared - 2.0 * cubed) * most;
    pq_light(signal * source).min(WHITE)
}

fn pq_light(signal: f32) -> f32 {
    let [m1, m2, c1, c2, c3] = PQ;
    let power = signal.powf(1.0 / m2);
    PQ_PEAK * ((power - c1).max(0.0) / (c2 - c3 * power)).powf(1.0 / m1)
}

fn pq_signal(light: f32) -> f32 {
    let [m1, m2, c1, c2, c3] = PQ;
    let power = (light / PQ_PEAK).min(1.0).powf(m1);
    ((c1 + c2 * power) / (1.0 + c3 * power)).powf(m2)
}

fn dot(one: [f32; 3], other: [f32; 3]) -> f32 {
    one.into_iter()
        .zip(other)
        .map(|(one, other)| one * other)
        .sum()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is between 0 and 255"
)]
fn encode(light: f32) -> u8 {
    let light = light.clamp(0.0, 1.0);
    let signal = if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055_f32.mul_add(light.powf(1.0 / 2.4), -0.055)
    };
    (signal * 255.0).round() as u8
}
