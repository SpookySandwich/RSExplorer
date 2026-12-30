# Where the interface lives, and where it should

The rule for this project: the interface is a WinUI library that happens to ship with a file
manager, not a file manager with a user interface sprinkled through it. This page maps today's
source onto that shape, so a change can be made in the right layer rather than the nearest one.

## The layers

| Layer | Holds | Knows about |
| --- | --- | --- |
| `ui/tokens` | colours, type ramp, radii, durations, easings, sampled from Explorer | nothing |
| `ui/primitives` | text and icon drawing, focus ring, fill layers, motion (fade, spring), hit testing, `ElementId` conventions | tokens |
| `ui/controls` | `Button`, `SplitButton`, `ToggleButton`, `CommandBar`, `MenuFlyout`, `MenuItem`, `TabView`, `NavigationView`, `ListView`/`ListViewRow`, `TreeView`, `ColumnHeader`, `TextBox`, `SearchBox`, `BreadcrumbBar`, `InfoBar`, `Tooltip`, `ProgressBar`, `ScrollBar`, `ContentDialog` | tokens, primitives, its own data and callbacks |
| `app/` | RSExplorer's screens: a folder pane, Home, This PC, Gallery, the command bar's contents, the menus' contents | the Shell through `shell/`, the controls |
| `shell/` | icons, thumbnails, properties, namespaces, file operations, context menus, places | Windows |

A control's contract is data in, callbacks out: `label`, `icon`, `state`, `on_click`, `children`.
It never opens a folder, never asks the Shell for anything, never names RSExplorer or Explorer. A
control that needs something from Windows gets it passed in, or the feature moves up into `app`.

## What exists today

| Source file | What it really is | Where it should go |
| --- | --- | --- |
| `fluent.rs` | the palette and type sizes | `ui/tokens` |
| `ui/primitives/icons.rs` | Windows glyphs and cached command images | `ui/primitives` |
| `text_mode.rs` | grayscale text for the window's chrome | `ui/primitives/text` |
| `motion.rs` | hover fades, springs, popup motion | `ui/primitives/motion` |
| `scrollbar.rs` | the permanent thumb | `ui/controls/scrollbar` |
| `input.rs` | text editing, caret, selection | `ui/controls/text_box` |
| `command_bar.rs` | CommandBar + flyouts + grid views — three controls in one file | `ui/controls/command_bar`, `ui/controls/menu_flyout`, `ui/controls/grid_view` |
| `context_menu.rs` | MenuFlyout for items, places and the pane | `ui/controls/menu_flyout`, contents in `app` |
| `classic_menu.rs` | the Shell's own menu, drawn by Windows | `shell/context_menu` |
| `tabs.rs` | TabView, and the window's caption | `ui/controls/tab_view` |
| `places_rail.rs` | NavigationView, given a tree | `ui/controls/navigation_view` |
| `places_tree.rs` | the tree's data: open branches, children | `app` (data), `ui/controls/tree_view` (drawing) |
| `details.rs` | ListView in Details mode, plus the folder's own row contents | `ui/controls/list_view` + `app` |
| `folder_views.rs` | ListView in its icon modes | `ui/controls/list_view` |
| `breadcrumbs.rs` | BreadcrumbBar, and the typed address box | `ui/controls/breadcrumb_bar`, `ui/controls/text_box` |
| `navigation_bar.rs` | the address row's composition: breadcrumb, search, back/forward | `app` |
| `view.rs` | the folder screen's composition, plus a shared `Button`, tooltip, splitter | `app`, with the pieces into `ui/controls` |
| `details_pane.rs`, `preview.rs` | two panes with the same anatomy | `app`, sharing one pane control |
| `page.rs`, `home.rs`, `namespace.rs`, `network.rs`, `volumes.rs`, `gallery.rs` | screens | `app` |
| `app.rs` | the folder's state and commands | `app` |
| `shell*.rs`, `listing.rs`, `namespace.rs`, `native_actions.rs`, `watch.rs`, `prefs.rs`, `windows_ui.rs` | Windows and the Shell | `shell` |
| `marquee.rs`, `dragdrop.rs` | selection and drag behaviour of a list | `ui/controls/list_view` |

## Signs a change is in the wrong layer

- A raw colour, radius or duration at a call site.
- A `.hover(…)`, `.active(…)` or focus style written by a screen.
- Two files that draw a button, a row, a tooltip, a flyout or a check mark.
- A control that mentions a folder, a Shell call, or the word RSExplorer.
- A number copied from a measurement into a screen instead of a control's default.
- A placeholder drawn and corrected a frame later.

## Doing it without stopping the work

Any change that touches a file moves it one step toward this shape: extract the control it draws,
put the metric in a token, delete the duplicate. A control is finished when its whole look and all
its states live in one place and its callers only pass data.
