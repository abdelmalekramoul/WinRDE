//! The app-icon size rule, kept free of Windows calls so it can be tested on any host.
//!
//! Two settings decide it: the bar size (small / normal / large) and the app-icon size
//! (Auto, or any size from 8 to 96 px). Auto follows Explorer: 16 / 24 / 32 px with the
//! bar size, and shrinks when the bar is thinner than that. The general "Icons" percentage scales the bar's other symbols (Start, tray,
//! clock and so on), not the app icons: applying it on top of Auto made the default 48 px
//! bar draw 14 px app icons (#490).

/// The smallest and the largest app icon the user may set, logical px. Any size in between is allowed: the shell draws
/// the icon at exactly that size.
pub const MIN: u32 = 8;
pub const MAX: u32 = 96;

/// What Auto draws: Explorer's icon for each bar size (small / normal / large), but never so large that it no longer
/// fits a thinner bar: 8 px of air are kept around it.
const AUTO: [i32; 3] = [16, 24, 32];

/// The app icon's size in logical px, before the display scale: follows the bar when `setting` is 0 (Auto), else the
/// chosen size. `bar_px` is the bar's thickness in logical px. `icons_pct` is the general "Icons" percentage; Auto
/// ignores it (see the module comment).
pub fn logical(bar_size: u8, icons_pct: u8, setting: u32, bar_px: i32) -> i32 {
    let _ = icons_pct;
    match setting {
        0 => AUTO[bar_size as usize % AUTO.len()].min(bar_px - 8).max(MIN as i32),
        px => px.clamp(MIN, MAX) as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_the_bar_size_not_the_icon_percentage() {
        // a normal bar draws Explorer's 24 px icon whatever the "Icons" percentage says
        assert_eq!(logical(1, 60, 0, 48), 24);
        assert_eq!(logical(1, 100, 0, 48), 24);
        assert_eq!(logical(0, 60, 0, 42), 16);
        assert_eq!(logical(2, 60, 0, 56), 32);
    }

    #[test]
    fn auto_shrinks_with_a_thin_bar() {
        assert_eq!(logical(1, 60, 0, 30), 22); // 8 px of air stay around it
        assert_eq!(logical(1, 60, 0, 20), 12);
        assert_eq!(logical(1, 60, 0, 10), MIN as i32); // never vanishes
    }

    #[test]
    fn a_chosen_size_is_free_inside_its_limits() {
        assert_eq!(logical(1, 60, 16, 48), 16);
        assert_eq!(logical(1, 60, 21, 48), 21);
        assert_eq!(logical(1, 60, 47, 20), 47); // the user's choice, even on a thin bar: painting clamps it to the button
        assert_eq!(logical(1, 60, 3, 48), MIN as i32);
        assert_eq!(logical(1, 60, 500, 48), MAX as i32);
    }
}
