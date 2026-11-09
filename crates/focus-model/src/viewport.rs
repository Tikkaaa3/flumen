/// Where a canvas view looks: the canvas point at the window's top-left
/// corner, in canvas units, and the zoom. Saved per Space, outside history.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Viewport {
    corner: [f32; 2],
    zoom: f32,
}

impl Viewport {
    /// `None` unless the corner is finite and the zoom finite and above
    /// zero.
    pub fn new(corner: [f32; 2], zoom: f32) -> Option<Viewport> {
        let fits = corner.iter().all(|v| v.is_finite()) && zoom.is_finite() && zoom > 0.0;
        fits.then_some(Viewport { corner, zoom })
    }

    pub fn corner(&self) -> [f32; 2] {
        self.corner
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewport_needs_a_finite_corner_and_a_positive_zoom() {
        assert_eq!(
            Viewport::new([-40.0, 1e6], 0.1).map(|v| (v.corner(), v.zoom())),
            Some(([-40.0, 1e6], 0.1))
        );
        for (corner, zoom) in [
            ([f32::NAN, 0.0], 1.0),
            ([0.0, f32::INFINITY], 1.0),
            ([0.0, 0.0], 0.0),
            ([0.0, 0.0], -1.0),
            ([0.0, 0.0], f32::INFINITY),
        ] {
            assert_eq!(Viewport::new(corner, zoom), None, "{corner:?} at {zoom}");
        }
    }
}
