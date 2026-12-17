//! The bar's six sections, in the order the user chose, each with a size of its own: pure rules, kept apart from the
//! Win32 code so they also compile and test on the host (`rustc --test plugins/topbar/src/sections.rs`).
//!
//! The bar looks like one bar but is made of sections:
//!   Start     the Windows button
//!   Controls  bar settings, Search, Task View
//!   Apps      pinned and running programs (takes the room the others leave)
//!   Tray      the tray icons and their chevron
//!   System    language, Wi-Fi, volume, touch keyboard, restart, shut down
//!   Clock     time and date
//!
//! The user's order is one line per section in `topbar-sections.txt`; a section's size is a percentage of its natural
//! width. Whatever the file says, `parse_order` returns every section exactly once, and `place` never lets two sections
//! overlap or leave the bar.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Start,
    Controls,
    Apps,
    Tray,
    System,
    Clock,
}

/// The default order, left to right: what the bar draws today.
pub const DEFAULT: [Section; 6] = [Section::Start, Section::Controls, Section::Apps, Section::Tray, Section::System, Section::Clock];

/// A section's size is a percentage of its natural width: 100 = unchanged; 0 in a file = not set.
pub const PCT_MIN: u32 = 50;
pub const PCT_MAX: u32 = 200;

impl Section {
    pub fn id(self) -> &'static str {
        match self {
            Section::Start => "start",
            Section::Controls => "controls",
            Section::Apps => "apps",
            Section::Tray => "tray",
            Section::System => "system",
            Section::Clock => "clock",
        }
    }

    pub fn from_id(s: &str) -> Option<Section> {
        DEFAULT.iter().copied().find(|x| x.id() == s.trim().to_ascii_lowercase())
    }
}

/// The order stored in `text` (one id per line). Unknown ids and repeats are dropped and the sections the file leaves
/// out come back at the end in their default order, so a hand-edited or damaged file can never lose a section.
pub fn parse_order(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::with_capacity(DEFAULT.len());
    for s in text.lines().filter_map(Section::from_id) {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    for s in DEFAULT {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// The text `parse_order` reads back to the same order.
pub fn format_order(order: &[Section]) -> String {
    order.iter().map(|s| format!("{}\n", s.id())).collect()
}

/// Moves the section at `from` to position `to` (a drag in the settings). False when nothing changed.
pub fn move_section(order: &mut Vec<Section>, from: usize, to: usize) -> bool {
    if from >= order.len() || to >= order.len() || from == to {
        return false;
    }
    let s = order.remove(from);
    order.insert(to, s);
    true
}

/// A size read from a file: 0 = not set (stays 0), anything else is kept inside the limits.
pub fn clamp_pct(v: u32) -> u32 {
    if v == 0 { 0 } else { v.clamp(PCT_MIN, PCT_MAX) }
}

/// The room one section takes in the bar: `x` from the bar's left edge and `w` wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub section: Section,
    pub x: i32,
    pub w: i32,
}

/// Puts the sections side by side in `order` inside a bar `total` px long.
///
/// `natural` is each section's natural width (a section missing there is 0 wide), `pct` its size setting (missing or 0 =
/// 100 %). The Apps section is the stretchy one: it gets what the others leave, but never less than `apps_min`. When
/// the others do not fit next to that minimum they all shrink in the same proportion, so the sections never overlap and
/// never leave the bar, however large the settings are. `gap` is the space between two sections (0 keeps the look of one bar).
pub fn place(total: i32, order: &[Section], natural: &[(Section, i32)], pct: &[(Section, u32)], gap: i32, apps_min: i32) -> Vec<Slot> {
    let total = total.max(0);
    // the gaps give way first on a bar too short even for them
    let gap = gap.max(0).min(total / (order.len() as i32 - 1).max(1));
    let nat = |s: Section| natural.iter().find(|(k, _)| *k == s).map_or(0, |(_, w)| (*w).max(0));
    let size = |s: Section| match pct.iter().find(|(k, _)| *k == s).map_or(0, |(_, p)| clamp_pct(*p)) {
        0 => nat(s),
        p => ((nat(s) as i64 * p as i64 + 50) / 100) as i32,
    };
    let gaps = gap * (order.len() as i32 - 1).max(0);
    let fixed: Vec<i32> = order.iter().map(|&s| if s == Section::Apps { 0 } else { size(s) }).collect();
    let has_apps = order.contains(&Section::Apps);
    let apps_min = if has_apps { apps_min.max(0) } else { 0 };
    let sum: i64 = fixed.iter().map(|&w| w as i64).sum();
    let room = (total - gaps - apps_min).max(0) as i64; // what the fixed sections may take
    let widths: Vec<i32> = if sum <= room {
        let apps = (total as i64 - gaps as i64 - sum).max(0) as i32;
        order.iter().zip(&fixed).map(|(&s, &w)| if s == Section::Apps { apps } else { w }).collect()
    } else {
        // too wide: every fixed section shrinks by the same ratio; the Apps section keeps its minimum (or what is left)
        let apps = (total - gaps).max(0).min(apps_min);
        order.iter().zip(&fixed).map(|(&s, &w)| if s == Section::Apps { apps } else { (w as i64 * room / sum.max(1)) as i32 }).collect()
    };
    let mut x = 0;
    let mut out = Vec::with_capacity(order.len());
    for (&section, w) in order.iter().zip(widths) {
        out.push(Slot { section, x, w });
        x += w + gap;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAT: [(Section, i32); 6] = [
        (Section::Start, 48),
        (Section::Controls, 120),
        (Section::Apps, 400),
        (Section::Tray, 90),
        (Section::System, 220),
        (Section::Clock, 90),
    ];

    /// No two slots overlap, none leaves the bar and the order is the one asked for.
    fn assert_sound(slots: &[Slot], total: i32, order: &[Section]) {
        assert_eq!(slots.iter().map(|s| s.section).collect::<Vec<_>>(), order);
        for s in slots {
            assert!(s.w >= 0 && s.x >= 0 && s.x + s.w <= total, "{s:?} leaves a bar of {total}");
        }
        for pair in slots.windows(2) {
            assert!(pair[0].x + pair[0].w <= pair[1].x, "{:?} overlaps {:?}", pair[0], pair[1]);
        }
    }

    #[test]
    fn a_missing_file_gives_the_default_order() {
        assert_eq!(parse_order(""), DEFAULT);
    }

    #[test]
    fn a_damaged_file_never_loses_or_doubles_a_section() {
        let o = parse_order("clock\nbogus\nclock\n  START \ntray");
        assert_eq!(o, [Section::Clock, Section::Start, Section::Tray, Section::Controls, Section::Apps, Section::System]);
        assert_eq!(o.len(), 6);
    }

    #[test]
    fn the_order_round_trips() {
        let mut o = DEFAULT.to_vec();
        assert!(move_section(&mut o, 5, 0)); // the clock to the far left
        assert_eq!(o[0], Section::Clock);
        assert_eq!(parse_order(&format_order(&o)), o);
        assert!(!move_section(&mut o, 2, 2));
        assert!(!move_section(&mut o, 0, 9));
    }

    #[test]
    fn apps_take_the_room_the_others_leave() {
        let slots = place(1000, &DEFAULT, &NAT, &[], 0, 100);
        assert_sound(&slots, 1000, &DEFAULT);
        assert_eq!(slots[2].w, 1000 - 48 - 120 - 90 - 220 - 90); // 432
        assert_eq!(slots.last().map(|s| s.x + s.w), Some(1000)); // one bar: the sections fill it edge to edge
    }

    #[test]
    fn sections_can_be_moved_and_keep_their_own_sizes() {
        let order = [Section::Clock, Section::Apps, Section::Start, Section::System, Section::Tray, Section::Controls];
        let slots = place(1200, &order, &NAT, &[(Section::Clock, 150), (Section::System, 50)], 0, 100);
        assert_sound(&slots, 1200, &order);
        assert_eq!(slots[0].w, 135); // 90 * 150 %
        assert_eq!(slots[3].w, 110); // 220 * 50 %
    }

    #[test]
    fn a_gap_between_sections_is_kept_and_nothing_overlaps() {
        let slots = place(1000, &DEFAULT, &NAT, &[], 6, 100);
        assert_sound(&slots, 1000, &DEFAULT);
        assert_eq!(slots[1].x, slots[0].x + slots[0].w + 6);
    }

    #[test]
    fn oversized_sections_shrink_together_instead_of_overlapping() {
        let big: Vec<(Section, u32)> = DEFAULT.iter().map(|&s| (s, 200)).collect();
        for total in [0, 50, 300, 640, 1000] {
            let slots = place(total, &DEFAULT, &NAT, &big, 4, 100);
            assert_sound(&slots, total, &DEFAULT);
        }
        // 640 px: 5 gaps of 4 and the 100 px minimum for the apps leave 520 px for the other five
        let slots = place(640, &DEFAULT, &NAT, &big, 4, 100);
        assert_eq!(slots[2].w, 100);
    }

    #[test]
    fn a_bar_without_an_apps_section_fills_nothing_it_was_not_given() {
        let order = [Section::Start, Section::Clock];
        let slots = place(500, &order, &NAT, &[], 0, 100);
        assert_sound(&slots, 500, &order);
        assert_eq!((slots[0].w, slots[1].w), (48, 90));
    }

    #[test]
    fn sizes_stay_inside_their_limits() {
        assert_eq!(clamp_pct(0), 0);
        assert_eq!(clamp_pct(5), PCT_MIN);
        assert_eq!(clamp_pct(900), PCT_MAX);
        let slots = place(2000, &[Section::Clock], &NAT, &[(Section::Clock, 900)], 0, 0);
        assert_eq!(slots[0].w, 180); // capped at 200 %
    }
}
