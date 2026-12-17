//! The bar's free size (a percentage of the normal bar) and the space between its icons: pure arithmetic, kept apart
//! from the Win32 code so it also compiles and tests on the host (`rustc --test plugins/topbar/src/bar_scale.rs`).
//!
//! Both settings are stored as one number in a file of their own, 0 meaning "not set": the bar then keeps the
//! old behaviour (the small / normal / large steps, a 4 px gap).

/// The smallest and the largest bar, in percent of the normal bar.
pub const PCT_MIN: u32 = 30;
pub const PCT_MAX: u32 = 200;

/// The app icon's size and the width of an icon-only button, in logical px, as the user may set them (0 = automatic).
pub const ICON_MIN: u32 = 8;
pub const ICON_MAX: u32 = 96;
pub const BTN_MIN: u32 = 16;
pub const BTN_MAX: u32 = 160;

/// The button width of the setting `v` in logical px; 0 stays 0 (automatic: the icon plus its air).
pub fn btn_px(v: u32) -> i32 {
    if v == 0 { 0 } else { v.clamp(BTN_MIN, BTN_MAX) as i32 }
}

/// The gap between two buttons when the setting is 0 (what the bar always used), and the limits of the setting.
/// Below `GAP_MIN` the hover and press shapes of two neighbours touch, so a chosen gap never goes under it.
pub const GAP_DEFAULT: i32 = 4;
pub const GAP_MIN: i32 = 2;
pub const GAP_MAX: i32 = 24;

/// The size setting as it is read from its file: 0 stays 0 (not set), anything else is kept inside the limits.
pub fn clamp_pct(v: u32) -> u32 {
    if v == 0 { 0 } else { v.clamp(PCT_MIN, PCT_MAX) }
}

/// The bar's thickness in logical px: `base` (the normal bar) moved by the step (small / normal / large) while no
/// percentage is set, else `base` scaled by the percentage.
pub fn bar_px(base: i32, step_delta: i32, pct: u32) -> i32 {
    match clamp_pct(pct) {
        0 => base + step_delta,
        p => ((base as i64 * p as i64 + 50) / 100) as i32,
    }
}

/// Which of the three size classes (small 0 / normal 1 / large 2) a bar belongs to. Everything that was tuned per
/// class (the app icon of Auto, the widest label, the widest button) follows the percentage through this.
pub fn size_class(step: u8, pct: u32) -> usize {
    match clamp_pct(pct) {
        0 => step as usize % 3,
        p if p < 90 => 0,
        p if p <= 115 => 1,
        _ => 2,
    }
}

/// The gap between buttons in logical px for the setting `v` (0 = the default).
pub fn gap_px(v: u32) -> i32 {
    if v == 0 { GAP_DEFAULT } else { (v.min(GAP_MAX as u32) as i32).max(GAP_MIN) }
}

/// The gap that really is used when `n` buttons of at least `min_w` each must fit in `room`: the wanted gap, or less
/// when it would push the row past the room. It never goes below 0, so two buttons never overlap.
pub fn fit_gap(gap: i32, room: i32, n: i32, min_w: i32) -> i32 {
    if n <= 1 {
        return gap.max(0);
    }
    let spare = (room - n * min_w.max(0)) / (n - 1);
    gap.min(spare).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_percentage_the_old_steps_decide() {
        assert_eq!(bar_px(48, -6, 0), 42);
        assert_eq!(bar_px(48, 0, 0), 48);
        assert_eq!(bar_px(48, 8, 0), 56);
    }

    #[test]
    fn a_percentage_scales_the_normal_bar() {
        assert_eq!(bar_px(48, 8, 100), 48); // the step no longer matters
        assert_eq!(bar_px(48, 0, 150), 72);
        assert_eq!(bar_px(48, 0, 50), 24);
        assert_eq!(bar_px(60, 0, 75), 45); // a side bar
        assert_eq!(bar_px(48, 0, 75), 36);
    }

    #[test]
    fn a_percentage_stays_inside_its_limits() {
        assert_eq!(clamp_pct(0), 0);
        assert_eq!(clamp_pct(10), PCT_MIN);
        assert_eq!(clamp_pct(900), PCT_MAX);
        assert_eq!(bar_px(48, 0, 900), 96);
        assert_eq!(bar_px(48, 0, 1), 14); // 30 %: a bar thinner than most icons
        assert_eq!(bar_px(48, 0, 50), 24);
    }

    #[test]
    fn size_classes_follow_the_steps_or_the_percentage() {
        assert_eq!(size_class(0, 0), 0);
        assert_eq!(size_class(1, 0), 1);
        assert_eq!(size_class(2, 0), 2);
        assert_eq!(size_class(7, 0), 1); // a bad file value cannot index out of range
        assert_eq!(size_class(2, 80), 0);
        assert_eq!(size_class(0, 100), 1);
        assert_eq!(size_class(0, 115), 1);
        assert_eq!(size_class(0, 130), 2);
    }

    #[test]
    fn a_button_width_is_free_inside_its_limits() {
        assert_eq!(btn_px(0), 0); // automatic
        assert_eq!(btn_px(40), 40);
        assert_eq!(btn_px(3), BTN_MIN as i32);
        assert_eq!(btn_px(900), BTN_MAX as i32);
    }

    #[test]
    fn the_gap_keeps_its_default_and_never_closes_up() {
        assert_eq!(gap_px(0), GAP_DEFAULT);
        assert_eq!(gap_px(1), GAP_MIN); // 1 would let neighbours touch
        assert_eq!(gap_px(8), 8);
        assert_eq!(gap_px(500), GAP_MAX);
    }

    #[test]
    fn a_row_that_does_not_fit_gives_up_gap_before_it_overlaps() {
        // 10 buttons of 40 px in 500 px: 100 px spare over 9 gaps
        assert_eq!(fit_gap(24, 500, 10, 40), 11);
        assert_eq!(fit_gap(4, 500, 10, 40), 4); // plenty of room: the wanted gap
        assert_eq!(fit_gap(24, 300, 10, 40), 0); // no room at all: touching, never overlapping
        assert_eq!(fit_gap(24, 100, 1, 40), 24); // a single button has no gap to give up
        assert_eq!(fit_gap(-3, 100, 1, 40), 0);
    }
}
