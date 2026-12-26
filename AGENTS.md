# RSExplorer development

Verify changes by building and running the app: `cargo build --release`, launch the binary, and look at the result. Screenshots of the running window are the ground truth for interface work. Prefer settling a design in the source before compiling, but build and launch whenever a change needs to be seen to be believed.

For changes that span multiple modules, assign disjoint files and agree on the interfaces before editing. Each author reviews their own work against the pinned GPUI Fast source. Check integrated entry points, ownership, and behavior before the source is delivered.

## Build the interface as a WinUI library, not as one screen

Treat every piece of the interface as a control in a UI library for Windows 11's look, and the app
as the thing that composes those controls. Write it as if the controls were to be published on their
own, for a different program to use.

- **Layers, innermost first.**
  `ui/tokens` — colours, type ramp, radii, motion durations and easings, sampled from Explorer, as
  named tokens (never raw `rgb(0x…)` in a control).
  `ui/primitives` — text, icon, focus ring, ink/fill layers, motion (fades, springs), hit testing.
  `ui/controls` — Button, SplitButton, ToggleButton, CommandBar, MenuFlyout and MenuItem, TabView,
  NavigationView, ListView and its rows, TreeView, ColumnHeader, TextBox, SearchBox, BreadcrumbBar,
  InfoBar, Tooltip, ProgressBar, ScrollBar, ContentDialog.
  `app/…` — RSExplorer's own screens, which only choose which controls to show and what to pass them.
  `shell/…` — Windows interop (icons, properties, namespaces, file operations, context menus).
- **Controls know nothing about Explorer or the Shell.** A control takes data and callbacks: a
  label, an icon, a state, `on_click`. It never opens a folder, never calls `SHGetFileInfo`, never
  mentions "RSExplorer". A feature that needs the Shell asks `app` for it.
- **Every visual state belongs to the control**: rest, hover, pressed, focus (keyboard and pointer
  shown differently), disabled, selected, and checked/toggled where it has one. The caller does not
  re-implement a hover fill or a focus ring at a call site, and two controls never share a hand-rolled
  copy of the same look.
- **Metrics come from the control, not from the screen being built.** If a button is 32 points tall
  with a 4-point corner and a 100 ms fade in Explorer, that belongs to the Button, once, and every
  place that uses a Button inherits it.
- **One owner per behaviour.** Hover tracking, press-to-release pairing, focus order, tooltips,
  flyout placement and dismissal live in the control (or in `ui/primitives`), so a bug fixed there is
  fixed everywhere. A call site that needs something the control cannot do gets the control extended,
  not a workaround copied in.
- **No placeholder content that changes later.** A control renders the data it was given; if the data
  is not there yet, it renders nothing or a shape that cannot be mistaken for data. Never draw a guess
  and correct it a frame later.
- **The app composes, and stays thin.** A screen is a composition of controls plus the data it
  fetches; it should not paint its own fills, measure its own type, or animate its own hover.

When you touch a file, move it toward this shape rather than away from it: extract the control, put
the metric in a token, delete the duplicate. A change that has to copy a control's look into a third
place is the signal that the control is missing a parameter.

## Words on screen

Never write a visible string in the source. Add a key to `locales/en.toml` and show it with
`tr(Text::Key)`, or `trf(Text::Key, &[&value])` when it has values.

- Say only what File Explorer says. Outside Settings and the welcome page, a string Windows doesn't
  have usually means the feature or message shouldn't be there.
- If File Explorer has the same label, add where Windows keeps it to `locales/windows.toml`. Pick
  the entry by meaning, not only by its English: "Program" is both software and a schedule.
- Otherwise translate it in every other file there. The build fails until you do.
- Write whole sentences. Other languages order and inflect words differently, so never join pieces.
- Don't word errors. Pass on the Windows error, or use `shell::windows_error(ERROR_…, "detail")`. The
  detail goes to standard error for developers and is never shown.
- Registry names, file names and key names are not labels. Leave them as literals.
- A width measured from Explorer fits its English word. Add `text_mode::growth` for the rest.
