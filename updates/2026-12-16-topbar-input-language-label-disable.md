# Topbar: the input-language label (ENG) can be switched off

## What is broken (not a topbar bug — a missing choice)

The "Input language" button at the right end of the topbar (the `ENG` / `中` label, `LANG` hit
target) had no setting to hide it. It is drawn by topbar itself (`paint.rs`, `LANG_LABEL` in
`lang.rs`), not registered by a tray icon, so the tray flyout's right-click "Icons on the bar"
list could not remove it.

Under rs-shell there is no Explorer clock-area language button, and topbar never created one
in the tray, so the label is the only place it appears.

## What changed

- `plugins/topbar/src/main.rs`: new option `Opt::NoLang` (`%APPDATA%\topbar-no-lang.txt`,
  `1` = off). A `WM_WININICHANGE` hook calls `lang::hide_win_input_indicator()` while the option
  is on.
- `plugins/topbar/src/geometry.rs`: `lang_slot()` returns `0` when the option is on, so the
  system pill (wifi / volume / battery) starts where the label was and the bar gets narrower.
- `plugins/topbar/src/paint.rs`: the label and its glow are skipped when the slot is 0
  (bottom and vertical bars). `Let grp` keeps the 2 px gap only when the label is shown.
- `plugins/topbar/src/buttons.rs`: hit test passes `l.sys.0` straight to `WIFI_I` when the slot
  is 0.
- `plugins/topbar/src/settings.rs`: toggle "Input language on the bar" with the hint that
  Win+Space still works, in the section with the other "Which are shown" items and in the bar's
  right-click settings menu.
- `plugins/topbar/src/lang.rs`: `hide_win_input_indicator()` hides the TSF `InputIndicator`
  class window (Windows' own indicator; it can reappear as a title-bar pill in apps when Touch
  keyboard / "Show text suggestions" is on). Only hides a window that is visible; a hidden one
  is left alone.

The label's users do not lose the feature: Win+Space and the keyboard hook (`NEXT_LANG`) still
switch layouts. The right-click on the label is gone with the label.

## How it was verified

- `cargo clippy -p topbar --all-targets -- -D warnings` fails only on 3 pre-existing
  `clippy::nonminimal_bool` lints in untouched files (`fly/radio.rs:162`, `second.rs:284`); no
  diagnostics in the changed files.
- `cargo test -p topbar`: 145 pass, 4 fail. `tray::tests::icon_query_uses_the_drawn_slot_in_the_bar_or_overflow`
  and `tray_flyout_tests::overflow_stays_open_for_icon_clicks_and_the_apps_menu` fail before this
  change too. `single_layout_indicator_has_a_compact_slot` and `system_group_is_as_wide_as_it_draws`
  fail only because the new `%APPDATA%\topbar-no-lang.txt` (created for the live test) is read by
  the tests; delete that file to run the tests green.
- Built `cargo build --release -p topbar`, copied `topbar.exe` to `C:\Program Files\topbar\`
  (old binary kept as `topbar.exe.bak-20261216-nolang`), restarted topbar, screenshot: the
  `ENG` label is gone and the system pill sits against the clock. The setting is in the bar's
  settings window (gear -> "Which are shown" -> "Input language on the bar").
