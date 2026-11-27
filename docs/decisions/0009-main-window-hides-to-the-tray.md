# 0009. With the companion on, closing the main window hides it

## Status

Accepted on 2026-11-12. That closing the main window keeps Flumen in the tray, and that a second launch brings the window back, was agreed on 2026-11-12.

## Context

With the floating companion on, closing the main window must leave Flumen running in the tray, and launching Flumen again must bring the window back. While it is closed, the window can be hidden with `ShowWindow`, or destroyed and built again on the way back. Both were designed and compared before the build.

`Shell` owns the pages, the `Ticker`, the save-health loop, and the replay runner. Each page holds view state that is not stored: the caret, the scroll position, and the verbs waiting in a load queue. Destroying the window drops that state, or moves each piece to the app level, and the replay runner loses the one window it drives. Hiding keeps all of it.

The measurements left little to win by destroying the window. With the seeded 20-page document open, the app's working set was 89.1 to 89.2 MB with the window shown, and the same after 10 s hidden, over 3 runs. An empty GPUI window measured 70.8 MB, so destroying the window could free 18 MB at most. A prototype measured no CPU difference between a hidden and a destroyed window, and GPUI drew no frames for a hidden one.

## Decision

- While the companion is on, `Float::main_may_close` turns the main window's Close into `MainCloseAsked`, and the controller hides the window with `Effect::Hide`. The window is never destroyed, so `Shell` and everything it owns live for the whole process.
- A second launch, the tray's "Open Flumen", and the popup's "Open Flumen" show the window again with `Effect::BringBack`.
- With the companion off, Close destroys the window, and the app quits once no `Shell` window remains. Close does the same when nothing on screen could bring a hidden window back, with no tray icon and no companion icon showing.

## Consequences

- Nothing may assume the main window is visible. `cx.windows()` holds it while it is hidden.
- GPUI's `activate_window` on the hidden window would put an invisible window in front, and it also sends a synthetic Alt press to the app the user is in. The window comes back only through `Effect::BringBack` and `Effect::Foreground`.
- A `WM_CLOSE` from outside the app, such as `taskkill` without `/f` or an installer, runs the same close handler, so it hides the window instead of ending the app.
- The quit rule is that no `Shell` window remains, not that no window remains. The companion's windows never keep the app open.
- The hidden window keeps its pages, layout caches, glyph atlas, and swap chain for the whole session.
- Turning the companion off brings a hidden main window back, so the window is never hidden with no way to reach it.
- Reversing this means moving the `Ticker`, the save health, and the replay runner to the app level, and deciding what each load queue does with a verb whose page is gone.
