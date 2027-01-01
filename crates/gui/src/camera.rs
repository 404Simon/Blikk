#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub(crate) view: [f32; 2],
    pub(crate) image: [f32; 2],
    pub(crate) closest: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Camera {
    pub(crate) zoom: f32,
    pub(crate) offset: [f32; 2],
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            offset: [0.0, 0.0],
        }
    }
}

pub(crate) fn fit([width, height]: [f32; 2], view: [f32; 2]) -> [f32; 2] {
    let scale = (view[0] / width.max(1.0)).min(view[1] / height.max(1.0));
    [width * scale, height * scale]
}

impl Camera {
    pub(crate) fn is_zoomed(&self) -> bool {
        self.zoom > 1.001
    }

    pub(crate) fn zoom_by(self, factor: f32, at: [f32; 2], frame: &Frame) -> Self {
        self.zoom_to(self.zoom * factor, at, frame)
    }

    pub(crate) fn zoom_to(self, zoom: f32, at: [f32; 2], frame: &Frame) -> Self {
        let zoom = zoom.clamp(1.0, frame.closest.max(1.0));
        let ratio = zoom / self.zoom;
        let [x, y] = self.offset;
        Self {
            zoom,
            offset: [at[0] - (at[0] - x) * ratio, at[1] - (at[1] - y) * ratio],
        }
        .within(frame)
    }

    pub(crate) fn pan(self, [dx, dy]: [f32; 2], frame: &Frame) -> Self {
        let [x, y] = self.offset;
        Self {
            offset: [x + dx, y + dy],
            ..self
        }
        .within(frame)
    }

    pub(crate) fn within(self, frame: &Frame) -> Self {
        let hold = |offset: f32, image: f32, view: f32| {
            let room = ((image * self.zoom - view) / 2.0).max(0.0);
            offset.clamp(-room, room)
        };
        let [x, y] = self.offset;
        Self {
            offset: [
                hold(x, frame.image[0], frame.view[0]),
                hold(y, frame.image[1], frame.view[1]),
            ],
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const VIEW: [f32; 2] = [1600.0, 900.0];

    fn frame(image: [f32; 2]) -> Frame {
        Frame {
            view: VIEW,
            image: fit(image, VIEW),
            closest: 8.0,
        }
    }

    fn pictured(camera: Camera, at: [f32; 2]) -> [f32; 2] {
        [
            (at[0] - camera.offset[0]) / camera.zoom,
            (at[1] - camera.offset[1]) / camera.zoom,
        ]
    }

    #[test]
    fn zooming_out_centres_the_photo_again() {
        let frame = frame([6000.0, 4000.0]);
        let camera = Camera::default()
            .zoom_by(4.0, [300.0, -200.0], &frame)
            .pan([90.0, 40.0], &frame)
            .zoom_to(1.0, [-500.0, 300.0], &frame);

        assert_eq!(camera, Camera::default());
    }

    proptest! {
        #[test]
        fn the_photo_never_leaves_the_view(
            width in 1_f32..9000.0,
            height in 1_f32..9000.0,
            steps in prop::collection::vec(
                (0.2_f32..5.0, -800_f32..800.0, -450_f32..450.0, -2000_f32..2000.0),
                0..20,
            ),
        ) {
            let frame = frame([width, height]);
            let mut camera = Camera::default();
            for (factor, x, y, pan) in steps {
                camera = camera.zoom_by(factor, [x, y], &frame).pan([pan, -pan], &frame);
                prop_assert!((1.0..=8.0).contains(&camera.zoom));
                for axis in 0..2 {
                    let size = frame.image[axis] * camera.zoom;
                    let edge = camera.offset[axis].abs() + frame.view[axis] / 2.0;
                    prop_assert!(size <= frame.view[axis] || edge <= size / 2.0 + 0.1);
                    prop_assert!(size > frame.view[axis] || camera.offset[axis].abs() < 0.1);
                }
            }
        }

        #[test]
        fn the_point_under_the_pointer_stays(
            x in -700_f32..700.0,
            y in -400_f32..400.0,
            factor in 1.5_f32..2.0,
        ) {
            let frame = frame([1600.0, 900.0]);
            let camera = Camera::default().zoom_by(3.0, [0.0, 0.0], &frame);
            let before = pictured(camera, [x, y]);
            let after = pictured(camera.zoom_by(factor, [x, y], &frame), [x, y]);

            prop_assert!((before[0] - after[0]).abs() < 0.05);
            prop_assert!((before[1] - after[1]).abs() < 0.05);
        }
    }
}
