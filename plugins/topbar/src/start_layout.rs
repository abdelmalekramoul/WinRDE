#[cfg(test)]
pub const COLS: usize = 4;
pub const TILE_W: i32 = 120;
pub const TILE_H: i32 = 88;
pub const GAP: i32 = 14;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TileSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl TileSize {
    pub fn from_setting(value: u32) -> Self {
        match value {
            1 => Self::Small,
            3 => Self::Large,
            _ => Self::Medium,
        }
    }

    #[cfg(test)]
    pub fn setting(self) -> u32 {
        match self {
            Self::Small => 1,
            Self::Medium => 2,
            Self::Large => 3,
        }
    }
}

pub fn tile_dimensions(size: TileSize) -> (i32, i32) {
    match size {
        TileSize::Small => (96, 72),
        TileSize::Medium => (TILE_W, TILE_H),
        TileSize::Large => (144, 104),
    }
}

/// Maximum number of tiles that fit with the standard gap and horizontal margins.
pub fn columns_for_width(width: i32, size: TileSize) -> usize {
    let (tile_w, _) = tile_dimensions(size);
    let available = (width - 32).max(0);
    ((available + GAP) / (tile_w + GAP)).max(1) as usize
}

/// Whether pinned-zone layout controls should be shown for the current preference.
pub fn pinned_layout_settings_visible(no_pins: bool) -> bool {
    !no_pins
}

/// Whether the pinned-app zone is currently allowed by the persisted preference.
pub fn pins_enabled(no_pins: bool) -> bool {
    pinned_layout_settings_visible(no_pins)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Tile(usize),
    Gap,
    Outside,
}

/// Reorder a value by moving it to the target index; invalid indices leave the order unchanged.
pub fn reordered<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from >= items.len() || to >= items.len() {
        return;
    }
    let item = items.remove(from);
    items.insert(to, item);
}

/// Four client-coordinate pixels separates a click from an intentional drag.
pub fn drag_started(origin: (i32, i32), current: (i32, i32)) -> bool {
    origin.0.abs_diff(current.0).max(origin.1.abs_diff(current.1)) >= 4
}

/// Distinguish a tile, an empty point inside the grid, and a drop outside the grid bounds.
pub fn drop_target(tiles: &[(usize, Rect)], bounds: Rect, x: i32, y: i32) -> DropTarget {
    if x < bounds.left || x >= bounds.right || y < bounds.top || y >= bounds.bottom {
        return DropTarget::Outside;
    }
    tiles.iter().find(|(_, tile)| x >= tile.left && x < tile.right && y >= tile.top && y < tile.bottom)
        .map_or(DropTarget::Gap, |(index, _)| DropTarget::Tile(*index))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub struct Layout {
    pub tiles: Vec<Rect>,
    pub tile_start: usize,
    pub tile_rows: usize,
    pub tile_scroll_max: usize,
    pub tile_w: i32,
    pub tile_h: i32,
    pub cols: usize,
    #[cfg(test)]
    pub split: bool,
    pub grid_bounds: Rect,
    pub list_left: i32,
    pub list_right: i32,
    pub list_top: i32,
    pub list_rows: usize,
    pub list_header: Option<i32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelMode {
    #[default]
    Compact,
    Wide,
}

/// Move the selected pinned tile with grid arrow keys (VK_LEFT/UP/RIGHT/DOWN).
#[cfg(test)]
pub fn move_tile(current: Option<usize>, key: u16, count: usize) -> Option<usize> {
    move_tile_in_columns(current, key, count, COLS)
}

pub fn move_tile_in_columns(current: Option<usize>, key: u16, count: usize, cols: usize) -> Option<usize> {
    if count == 0 || cols == 0 {
        return None;
    }
    let cols = cols.max(1);
    let i = current.unwrap_or(0).min(count - 1);
    let col = i % cols;
    let row = i / cols;
    Some(match key {
        0x25 => if col == 0 { i } else { i - 1 },
        0x27 => if col + 1 == cols || i + 1 == count { i } else { i + 1 },
        0x26 => if row == 0 { i } else { i - cols },
        0x28 => {
            let next = i + cols;
            if next >= count { i } else { next }
        },
        _ => i,
    })
}

/// Hide pinned shortcuts from All apps, but leave search results unchanged.
pub fn listed_apps(paths: &[String], pinned: &[usize], query: &str) -> Vec<usize> {
    paths.iter().enumerate().filter_map(|(i, path)| {
        let shown = if query.is_empty() { !pinned.contains(&i) } else { !path.starts_with("group:") };
        shown.then_some(i)
    }).collect()
}

pub fn layout(
    pinned: usize,
    width: i32,
    height: i32,
    store_bottom: i32,
    no_pins: bool,
    empty_query: bool,
    scroll_rows: usize,
    tile_size: TileSize,
    panel_mode: PanelMode,
    start_left: bool,
) -> Layout {
    let show_grid = pinned > 0 && pinned_layout_settings_visible(no_pins) && empty_query;
    let split = show_grid && panel_mode == PanelMode::Wide && start_left;
    let (tile_w, tile_h) = tile_dimensions(tile_size);
    let grid_width = if split { width / 2 - 24 } else { width };
    let cols = columns_for_width(grid_width, tile_size);
    let list_left = if split { width / 2 + 8 } else { 12 };
    let list_right = width - 12;
    let (tiles, tile_start, tile_rows, tile_scroll_max, list_top, list_header, grid_bounds) = if show_grid {
        let rows = pinned.div_ceil(cols);
        let grid_left = if split { 16 } else { (width - cols as i32 * tile_w - (cols as i32 - 1) * GAP) / 2 };
        let tile_top = store_bottom + 32;
        let available_height = if split { height - tile_top - 76 } else { height - 76 - 40 - 26 - tile_top };
        let max_rows = (available_height.max(0) / (tile_h + GAP)).max(1) as usize;
        let tile_rows = rows.min(max_rows);
        let scroll_max = rows.saturating_sub(tile_rows);
        let scroll = scroll_rows.min(scroll_max);
        let tile_start = scroll * cols;
        let end = pinned.min((scroll + tile_rows) * cols);
        let tiles: Vec<_> = (tile_start..end).map(|i| {
            let col = i % cols;
            let row = i / cols - scroll;
            let x = grid_left + col as i32 * (tile_w + GAP);
            let y = tile_top + row as i32 * (tile_h + GAP);
            Rect { left: x, top: y, right: x + tile_w, bottom: y + tile_h }
        }).collect();
        let grid_right = if split { width / 2 - 8 } else { (grid_left + cols as i32 * (tile_w + GAP) - GAP).min(width - 12) };
        let header = tile_top + tile_rows as i32 * (tile_h + GAP) - GAP;
        let grid_bottom = tile_top + tile_rows as i32 * (tile_h + GAP) - GAP;
        (tiles, tile_start, tile_rows, scroll_max, if split { tile_top + 24 } else { header + 24 }, Some(if split { tile_top } else { header }), Rect { left: grid_left, top: tile_top, right: grid_right, bottom: grid_bottom })
    } else {
        (Vec::new(), 0, 0, 0, store_bottom, None, Rect { left: 0, top: 0, right: 0, bottom: 0 })
    };
    let list_bottom = height - 76;
    let list_rows = ((list_bottom - list_top).max(0) / 40).clamp(1, 10) as usize;
    Layout { tiles, tile_start, tile_rows, tile_scroll_max, tile_w, tile_h, cols, #[cfg(test)] split, grid_bounds, list_left, list_right, list_top, list_rows, list_header }
}

#[cfg(test)]
mod pin_visibility_tests {
    use super::{pins_enabled, pinned_layout_settings_visible};

    #[test]
    fn pinned_layout_settings_are_hidden_only_when_pins_are_disabled() {
        assert!(pinned_layout_settings_visible(false));
        assert!(!pinned_layout_settings_visible(true));
    }

    #[test]
    fn pins_are_enabled_by_the_default_zero_value() {
        let default_value = 0u32;
        let disabled_value = 1u32;
        assert!(pins_enabled(default_value != 0));
        assert!(!pins_enabled(disabled_value != 0));
    }
}


#[cfg(test)]
mod tests {
    use super::{layout, listed_apps, move_tile, PanelMode, Rect, TileSize, COLS, GAP, TILE_H, TILE_W};

    #[test]
    fn reorder_moves_an_item_to_the_target_position_and_preserves_the_others() {
        let mut items = ["A", "B", "C", "D"].to_vec();
        super::reordered(&mut items, 1, 3);
        assert_eq!(items, ["A", "C", "D", "B"]);
        super::reordered(&mut items, 3, 1);
        assert_eq!(items, ["A", "B", "C", "D"]);
        super::reordered(&mut items, 2, 2);
        assert_eq!(items, ["A", "B", "C", "D"]);
    }

    #[test]
    fn drag_requires_four_pixels_and_drop_classifies_tile_gap_and_outside() {
        use super::{DropTarget, drag_started, drop_target};
        let tiles = [(0, Rect { left: 10, top: 10, right: 30, bottom: 30 }), (1, Rect { left: 40, top: 10, right: 60, bottom: 30 })];
        let bounds = Rect { left: 10, top: 10, right: 60, bottom: 30 };
        assert!(!drag_started((20, 20), (22, 22)));
        assert!(drag_started((20, 20), (24, 20)));
        assert_eq!(drop_target(&tiles, bounds, 15, 15), DropTarget::Tile(0));
        assert_eq!(drop_target(&tiles, bounds, 35, 15), DropTarget::Gap);
        assert_eq!(drop_target(&tiles, bounds, 61, 15), DropTarget::Outside);
    }

    #[test]
    fn arrows_move_selection_within_the_four_column_grid() {
        assert_eq!(move_tile(Some(5), 0x25, 9), Some(4));
        assert_eq!(move_tile(Some(3), 0x27, 9), Some(3));
        assert_eq!(move_tile(Some(5), 0x27, 9), Some(6));
        assert_eq!(move_tile(Some(5), 0x26, 9), Some(1));
        assert_eq!(move_tile(Some(5), 0x28, 9), Some(5));
        assert_eq!(move_tile(Some(0), 0x26, 9), Some(0));
        assert_eq!(move_tile(Some(8), 0x27, 9), Some(8));
        assert_eq!(move_tile(Some(8), 0x26, 9), Some(4));
        assert_eq!(move_tile(Some(4), 0x28, 9), Some(8));
        assert_eq!(move_tile(None, 0x28, 0), None);
    }

    #[test]
    fn tile_size_choices_have_stable_dimensions_and_medium_is_default() {
        use super::{tile_dimensions, TileSize};

        assert_eq!(TileSize::default(), TileSize::Medium);
        assert_eq!(TileSize::from_setting(0), TileSize::Medium);
        assert_eq!(TileSize::from_setting(1).setting(), 1);
        assert_eq!(TileSize::from_setting(3).setting(), 3);
        assert_eq!(tile_dimensions(TileSize::Small), (96, 72));
        assert_eq!(tile_dimensions(TileSize::Medium), (120, 88));
        assert_eq!(tile_dimensions(TileSize::Large), (144, 104));
    }

    #[test]
    fn tile_columns_adapt_to_configured_size_and_available_width() {
        use super::{columns_for_width, TileSize};

        assert_eq!(columns_for_width(560, TileSize::Small), 4);
        assert_eq!(columns_for_width(560, TileSize::Medium), 4);
        assert_eq!(columns_for_width(560, TileSize::Large), 3);
        assert_eq!(columns_for_width(380, TileSize::Small), 3);
        assert_eq!(columns_for_width(380, TileSize::Medium), 2);
        assert_eq!(columns_for_width(380, TileSize::Large), 2);
    }

    #[test]
    fn compact_stays_stacked_and_wide_left_splits_grid_and_app_list() {
        use super::{layout, PanelMode, TileSize};

        let compact = layout(8, 560, 640, 128, false, true, 0, TileSize::Medium, PanelMode::Compact, true);
        assert!(!compact.split);
        assert_eq!(compact.list_left, 12);
        let wide_left = layout(8, 760, 640, 128, false, true, 0, TileSize::Medium, PanelMode::Wide, true);
        assert!(wide_left.split);
        assert_eq!(wide_left.cols, 2);
        assert!(wide_left.tiles.iter().all(|tile| tile.right <= wide_left.list_left));
        assert!(wide_left.list_left < wide_left.list_right);
        assert_eq!(wide_left.list_header, Some(160));
        assert_eq!(wide_left.list_top, 184);
        let wide_center = layout(8, 760, 640, 128, false, true, 0, TileSize::Medium, PanelMode::Wide, false);
        assert!(!wide_center.split);
        assert_eq!(wide_center.list_left, 12);
    }

    #[test]
    fn all_tile_sizes_stay_inside_their_grid_and_away_from_the_split_list() {
        use super::{layout, PanelMode, TileSize};

        for tile_size in [TileSize::Small, TileSize::Medium, TileSize::Large] {
            let result = layout(20, 760, 640, 128, false, true, 0, tile_size, PanelMode::Wide, true);
            assert!(result.tiles.iter().all(|tile| {
                tile.left >= result.grid_bounds.left
                    && tile.right <= result.grid_bounds.right
                    && tile.top >= result.grid_bounds.top
                    && tile.bottom <= result.grid_bounds.bottom
                    && tile.right <= result.list_left
            }));
            assert!(result.list_right <= 760);
        }
    }

    #[test]
    fn tile_navigation_uses_the_layout_column_count() {
        use super::move_tile_in_columns;

        assert_eq!(move_tile_in_columns(Some(1), 0x28, 8, 2), Some(3));
        assert_eq!(move_tile_in_columns(Some(6), 0x28, 8, 2), Some(6));
        assert_eq!(move_tile_in_columns(Some(2), 0x27, 8, 2), Some(3));
        assert_eq!(move_tile_in_columns(Some(3), 0x27, 8, 2), Some(3));
    }

    #[test]
    fn pinned_tiles_use_four_columns_and_agreed_dimensions() {
        let result = layout(9, 560, 640, 128, false, true, 0, TileSize::Medium, PanelMode::Compact, false);
        assert_eq!((TILE_W, TILE_H, GAP, COLS), (120, 88, 14, 4));
        assert_eq!(result.tiles.len(), 9);
        assert_eq!(result.tiles[0], Rect { left: 19, top: 160, right: 139, bottom: 248 });
        assert_eq!(result.tiles[3].left, 421);
        assert_eq!(result.tiles[4].top - result.tiles[0].top, 102);
    }

    #[test]
    fn disabled_pins_search_and_empty_grid_keep_the_legacy_list_position() {
        for (count, no_pins, empty_query) in [(5, true, true), (5, false, false), (0, false, true)] {
            let result = layout(count, 560, 640, 128, no_pins, empty_query, 0, TileSize::Medium, PanelMode::Compact, false);
            assert!(result.tiles.is_empty());
            assert_eq!(result.list_top, 128);
            assert_eq!(result.list_header, None);
        }
    }

    #[test]
    fn list_starts_after_grid_and_keeps_visible_rows() {
        let result = layout(8, 560, 640, 128, false, true, 0, TileSize::Medium, PanelMode::Compact, false);
        assert_eq!(result.list_top, 374);
        assert_eq!(result.list_rows, 4);
        assert!(result.tiles.iter().all(|r| r.right <= 560 && r.bottom <= result.list_header.unwrap()));
        assert!(result.list_rows >= 1);
    }

    #[test]
    fn tile_scroll_clamps_and_list_excludes_pins_only_without_search() {
        let result = layout(32, 560, 640, 128, false, true, usize::MAX, TileSize::Medium, PanelMode::Compact, false);
        assert_eq!((result.tile_start, result.tile_rows, result.tiles.len()), (20, 3, 12));
        assert_eq!(result.tiles.last().unwrap().top - result.tiles[0].top, 2 * (TILE_H + GAP));
        let paths = ["A.lnk", "B.lnk", "C.lnk", "group:Tools", "Tools\\D.lnk"].map(str::to_string);
        assert_eq!(listed_apps(&paths, &[1, 4], ""), [0, 2, 3]);
        assert_eq!(listed_apps(&paths, &[1, 4], "Tools"), [0, 1, 2, 4]);
    }
}
