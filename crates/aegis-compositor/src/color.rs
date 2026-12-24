/// Straight-alpha sRGB color used by paint commands and the software
/// rasterizer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self::new(0, 0, 0, 0);
    pub const BLACK: Self = Self::new(0, 0, 0, 255);
    pub const WHITE: Self = Self::new(255, 255, 255, 255);

    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[must_use]
    pub const fn is_transparent(self) -> bool {
        self.a == 0
    }

    /// Source-over compositing of `self` over `backdrop`, in straight-alpha
    /// 8-bit sRGB. The calculation uses f32 internally but rounds back to
    /// bytes so software output is deterministic across platforms.
    #[must_use]
    pub fn over(self, backdrop: Self) -> Self {
        if self.a == 0 {
            return backdrop;
        }
        if self.a == 255 {
            return self;
        }
        let src_a = f32::from(self.a) / 255.0;
        let dst_a = f32::from(backdrop.a) / 255.0;
        let out_a = src_a + dst_a * (1.0 - src_a);
        if out_a <= f32::EPSILON {
            return Self::TRANSPARENT;
        }
        let blend = |src: u8, dst: u8| -> u8 {
            let src = f32::from(src) / 255.0;
            let dst = f32::from(dst) / 255.0;
            let value = (src * src_a + dst * dst_a * (1.0 - src_a)) / out_a;
            (value.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        Self::new(
            blend(self.r, backdrop.r),
            blend(self.g, backdrop.g),
            blend(self.b, backdrop.b),
            (out_a.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    /// Alpha-composite `self` over `backdrop` using an additional coverage
    /// multiplier in `0.0..=1.0`. Used by the software rasterizer for
    /// anti-aliased rectangle edges.
    #[must_use]
    pub fn over_with_coverage(self, backdrop: Self, coverage: f32) -> Self {
        let coverage = coverage.clamp(0.0, 1.0);
        if coverage <= 0.0 || self.a == 0 {
            return backdrop;
        }
        let alpha = (f32::from(self.a) * coverage).round() as u8;
        Self::new(self.r, self.g, self.b, alpha).over(backdrop)
    }

    /// The color between `self` and `other`. Transparent colors do not change the
    /// hue.
    #[must_use]
    pub fn mixed_with(self, other: Self, part: f32) -> Self {
        let own_weight = f32::from(self.a) * (1.0 - part);
        let other_weight = f32::from(other.a) * part;
        let alpha = own_weight + other_weight;
        if alpha <= 0.0 {
            return Self::TRANSPARENT;
        }
        let channel = |own: u8, other: u8| {
            let sum = f32::from(own) * own_weight + f32::from(other) * other_weight;
            (sum / alpha).round() as u8
        };
        Self::new(
            channel(self.r, other.r),
            channel(self.g, other.g),
            channel(self.b, other.b),
            alpha.round() as u8,
        )
    }
}
