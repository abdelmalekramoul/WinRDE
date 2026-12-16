# Kaspersky tray icon right-click does not open its menu

## What is broken

Right-clicking the Kaspersky (red) tray icon in the WinRust topbar does nothing.

`plugins/topbar/src/tray.rs::tray_click` posts the click messages to the icon's owner window the way
Explorer does, but it sent `WM_CONTEXTMENU` and `NIN_SELECT` only for icons that set
`NOTIFYICON_VERSION_4`. Windows Explorer sends those two messages from version 3 on, too
(see the `Shell_NotifyIcon` remarks and the tray implementations in zebar / Seelen-UI). An icon that
shows its menu only on `WM_CONTEXTMENU` and registered version 3 never got that message.

## What changed

- `plugins/topbar/src/tray.rs`: `tray_click` now sends `WM_CONTEXTMENU` (right click) and
  `NIN_SELECT` (left click) for `ver >= 3`. Version 0 and 2 icons still get only the raw button
  messages, as before.
- Add two tests: `a_version_3_icon_gets_the_context_menu_message_too` and
  `a_version_0_icon_gets_no_extra_messages`.

## How it was verified

- `cargo test -p topbar tray::tests` -> the two new tests pass.
- `icon_query_uses_the_drawn_slot_in_the_bar_or_overflow` fails in `tray::tests` both with and
  without this change (it also fails on the unmodified upstream `origin/main`), so it is a
  pre-existing failure.
- The live Kaspersky icon was NOT clicked to confirm the menu, because the user asked that the real
  bar not be touched. This needs a manual test after the bar is rebuilt and restarted.
