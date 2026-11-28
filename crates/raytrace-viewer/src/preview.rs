//! Choosing the live preview's resolution from how long its frames take.

use std::time::Duration;

/// Preview frames should take about this long for the view to keep up with
/// the mouse.
const TARGET: Duration = Duration::from_millis(50);

/// What the image size is divided by for previews: 1 (full), 2 or 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewScale(u32);

impl Default for PreviewScale {
    fn default() -> Self {
        Self(2)
    }
}

impl PreviewScale {
    pub fn divisor(self) -> u32 {
        self.0
    }

    /// The scale to use after a preview at this one took `took`. Each step
    /// changes the pixel count fourfold, so it only gets finer when a frame
    /// four times as costly would still fit the target, and coarser once
    /// frames take twice the target.
    pub fn adjust(self, took: Duration) -> Self {
        if took > TARGET * 2 && self.0 < 4 {
            Self(self.0 * 2)
        } else if took * 4 < TARGET && self.0 > 1 {
            Self(self.0 / 2)
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_follows_frame_times_within_limits() {
        let ms = Duration::from_millis;
        let s = PreviewScale::default();
        assert_eq!(s.adjust(ms(10)).divisor(), 1, "fast frames go to full resolution");
        assert_eq!(s.adjust(ms(30)).divisor(), 2, "near the target stays put");
        assert_eq!(s.adjust(ms(300)).divisor(), 4, "slow frames get coarser");
        assert_eq!(s.adjust(ms(300)).adjust(ms(300)).divisor(), 4, "never coarser than a quarter");
        assert_eq!(s.adjust(ms(1)).adjust(ms(1)).divisor(), 1, "never finer than full");
    }
}
