use serde::{Deserialize, Serialize};

/// Fallback scale factor used when a caller passes a non-positive or non-finite value.
const DEFAULT_SCALE_FACTOR: f64 = 1.0;
/// Minimum physical pixel extent for a valid non-empty bounding box.
const MIN_PIXEL_EXTENT: f64 = 1.0;
/// Fallback origin coordinate used when an origin component is non-finite.
const FALLBACK_ORIGIN: f64 = 0.0;

/// Coordinate system in which [`crate::UiSnapshot`] widget bounds are expressed.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(tag = "space", rename_all = "kebab-case")]
pub enum CoordinateSpace {
    /// Logical coordinates relative to the captured viewport origin `(0, 0)`.
    #[default]
    Viewport,
    /// Logical coordinates relative to a window whose top-left sits at `origin` in the capture.
    Window { origin: [f64; 2] },
    /// Logical coordinates in global screen space.
    Screen,
}

impl CoordinateSpace {
    /// Returns the finite `[dx, dy]` logical offset to add to widget bounds in this space.
    #[must_use]
    pub fn origin_offset(self) -> [f64; 2] {
        match self {
            Self::Viewport | Self::Screen => [FALLBACK_ORIGIN, FALLBACK_ORIGIN],
            Self::Window { origin } => [
                if origin[0].is_finite() {
                    origin[0]
                } else {
                    FALLBACK_ORIGIN
                },
                if origin[1].is_finite() {
                    origin[1]
                } else {
                    FALLBACK_ORIGIN
                },
            ],
        }
    }
}

/// Logical rectangle in window, viewport, or screen coordinates.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    /// Returns `true` when dimensions are finite and strictly positive.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }

    /// Converts logical coordinates in [`CoordinateSpace::Viewport`] into rounded physical
    /// pixel `[x, y, w, h]`.
    #[must_use]
    pub fn to_pixel_box(&self, scale_factor: f64) -> [u32; 4] {
        self.to_pixel_box_in_space(CoordinateSpace::Viewport, scale_factor)
    }

    /// Converts logical coordinates in `space` into rounded physical pixel `[x, y, w, h]`.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped non-negative pixel bounds"
    )]
    pub fn to_pixel_box_in_space(&self, space: CoordinateSpace, scale_factor: f64) -> [u32; 4] {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            DEFAULT_SCALE_FACTOR
        };
        let [ox, oy] = space.origin_offset();
        let px_x = ((self.x + ox) * scale).max(0.0).round() as u32;
        let px_y = ((self.y + oy) * scale).max(0.0).round() as u32;
        let px_w = (self.width * scale).max(MIN_PIXEL_EXTENT).round() as u32;
        let px_h = (self.height * scale).max(MIN_PIXEL_EXTENT).round() as u32;
        [px_x, px_y, px_w, px_h]
    }

    /// Intersection-over-Union (`IoU`) with `other` in `[0.0, 1.0]`.
    ///
    /// Returns `0.0` when either rectangle is invalid or the two do not overlap.
    #[must_use]
    pub fn iou(&self, other: &Self) -> f64 {
        if !self.is_valid() || !other.is_valid() {
            return 0.0;
        }
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = (self.x + self.width).min(other.x + other.width);
        let y2 = (self.y + self.height).min(other.y + other.height);
        let inter_w = (x2 - x1).max(0.0);
        let inter_h = (y2 - y1).max(0.0);
        let inter = inter_w * inter_h;
        if inter <= 0.0 {
            return 0.0;
        }
        let union = self.width * self.height + other.width * other.height - inter;
        if union <= 0.0 {
            0.0
        } else {
            (inter / union).clamp(0.0, 1.0)
        }
    }
}
