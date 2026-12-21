# Andril

A macOS-style dock that replaces the Windows taskbar. Nothing is drawn while
it is hidden, which is the point on an OLED panel.

## Running

```
cargo run --release      # replace the taskbar with the dock
andril quit              # stop, and bring the taskbar back
andril restore           # bring the taskbar back, whatever state things are in
andril autostart on|off  # start at sign-in, or stop doing so
```

Push the pointer into the bottom edge of the screen to reveal the dock.

- Click a closed app to open it. For one window, click to focus or restore it,
  or to minimise it if focused. For multiple windows, click the stacked icon
  to open the thumbnail picker immediately.
- Right-click an app to select a window by title or choose **Show All Windows**
  for a visual overview. Use the arrow keys and Enter to choose a window, and
  Escape to dismiss the overview.
- **New Window** opens a browser window for Chrome, Edge and Firefox.
  **Open Another** requests a launch for other apps, which may reuse an existing window.
- An app with more than one window open shows its icon stacked like a
  pile of cards: each extra window lays a copy on top, a little higher and
  further right, up to two, set apart by soft shadows. (An Andril addition; the
  macOS Dock shows one icon however many windows there are.)
- Rest the pointer on a stacked icon and a picker opens above it with a
  live thumbnail and the title of each window, most recent first; click one
  to bring it forward. It closes when the pointer leaves both, and never
  takes focus from the window you are in. (Also an Andril addition.)
- Minimised windows are grouped under their app icon. Right-click the icon
  to restore a specific window, or select it from the thumbnail picker.
- The grid button on the left opens the Apps window. Right-click it to quit Andril.
- Press and release the **Windows key** on its own to bring the dock up
  without the mouse. It stays until you click somewhere else or press the
  key again; once the pointer has been over it, it hides as usual when the
  pointer leaves.

Kept apps are saved in `%APPDATA%\Andril\pins.txt`.

## The menu bar

Click the down chevron beside the network icon to open Windows 11's hidden
tray icons below the bar. Click again to close the tray. The bar stays
visible while the tray is open.

Andril draws a glass panel around Explorer's live icons. Clicks go directly
to Windows, including right-clicks and double-clicks. If Andril cannot
match the icons to their buttons, it leaves the native panel visible.
The chevron currently requires English Windows 11. If Explorer's overflow
is unavailable, Andril opens Taskbar settings.

Keep the Windows taskbar at the bottom so auto-hide can release its screen
space. To move a pinned icon into the panel, turn
off its switch under **Other system tray icons** and leave the hidden
icon menu enabled.

What the taskbar showed that the dock does not, in a strip along the top
of the screen as on macOS.

- **Left:** the system menu (the dotted mark) with About This PC, System
  Settings, Microsoft Store, Force Quit (Task Manager), Sleep, Restart,
  Shut Down, Lock Screen and Log Out. Restart, Shut Down and Log Out ask
  first and go ahead on their own after 60 seconds, as macOS does. Next to
  it, the frontmost app's name, with Hide, Hide Others, Show All and Quit.
- **Right:** network, sound, battery (on PCs that have one), Control
  Center, and the date and time in your language and 12/24-hour format.
  Each opens a frosted panel underneath it, as on macOS:
  - **Control Center:** Wi-Fi (or Ethernet) and Bluetooth, with round
    buttons that switch the radios on and off; Display and Sound sliders.
    The Display slider changes the monitor's own brightness over DDC/CI
    and appears only for displays that support it. In HDR, where monitors
    lock their own brightness, it greys out ("SDR brightness not
    available") and an HDR Brightness slider appears under it, setting
    Windows' SDR content brightness (80 to 480 nits, as in Settings >
    Display > HDR). Windows only documents reading that value; changing
    it uses the same undocumented call Settings makes. Clicking the Sound
    module opens the Sound panel.
  - **Sound:** a volume slider and the output devices, the default one
    highlighted. Windows offers no public way to change the default
    output, so clicking a device opens Sound settings.
  - **Wi-Fi:** an on/off switch, the current network, known networks
    (click to join) and other networks (Windows asks for their password).
    Recent Windows versions list networks only when apps may use location;
    the panel says so and links to the setting. Without a Wi-Fi adapter it
    shows Ethernet instead.
  - **Battery:** charge and power source.
  - **Clock:** this month's calendar, Notification Center (Windows' own,
    Win+N) and Date & Time settings.

  Clicking elsewhere or pressing Escape closes a panel; clicking its item
  again does too.
- It reserves its strip like the taskbar did, so maximised windows stop
  below it, and it gets out of the way of full-screen apps.
- `andril menu-bar auto-hide` hides it until the pointer pushes into the
  top edge, like the dock; `andril menu-bar always-shown` brings it back
  (the default). The choice is kept in `%APPDATA%\Andril\menu-bar.txt`.

Everything the panels show is read once a second on a background thread
(monitor brightness every five seconds, as asking the display is slow), and
changes such as dragging a slider are carried out there too, so the panels
never wait on Windows. The menu bar and an open panel are only redrawn
when something they show changes.

## The Apps window

Every installed app, searchable, modelled on the Apps view of Spotlight in
current macOS: a floating frosted panel in the upper middle of the screen,
with a search field, category tabs along the top, and a More button that
switches between a grid and a list.

- Open it with the grid button or with **Win+Space** (like ⌘-Space), which
  puts you straight into the search field. Either again closes it. Windows
  shortcuts such as Win+E and Win+Shift+S still work, and Ctrl+Esc still
  opens Start. Win+Space no longer switches keyboard layouts;
  Alt+Shift still does.
- Type to search every app by name. Matches rank exact, then prefix, then
  word start, then initials (`vsc` finds Visual Studio Code), then anywhere
  in the name. Return opens the highlighted app (the best match while
  searching); the arrow keys, Page Up/Down, Home and End move the highlight.
- Click a category tab to see only those apps. Windows records no category
  for desktop programs, so they are a best guess from each app's name and
  target (`src/launcher/category.rs`); anything unrecognised is in Other.
- **⋯** chooses Grid or List; the choice is kept in
  `%APPDATA%\Andril\apps-view.txt`.
- Escape clears the search, then closes. Clicking outside the panel closes.
- Right-click an app: **Open**, **Keep in Dock**, **Show in Explorer**, or
  **Hide from Apps**. Hidden apps are listed in `%APPDATA%\Andril\hidden.txt`,
  one ID per line; delete a line to bring an app back.
- Files are not searched. This PC opens Explorer for that.

Where the list comes from: `shell:AppsFolder`, the public view of the same
merged catalog Start uses (packaged apps plus both Start Menu `Programs`
folders, de-duplicated by AppUserModelID). One enumeration gives the whole
list, with no registry scan and no search index. Entries are kept by what
they point at: programs, Store apps, shell folders and app links such as
`steam://` stay; documents, web links, scripts, uninstallers and shortcuts
whose program no longer exists are dropped (`src/launcher/catalog.rs`).

The list and icons are prepared on background threads at startup, so the
first open is instant. The list is re-read in the background each time the
window opens; nothing runs while it is closed. The frosted glass is a blurred
copy of what is on screen behind the panel, taken as it opens.

The same list and launcher are available from the command line:

```powershell
cargo run -- catalog                 # name, app ID, target; tab-separated
cargo run -- catalog visual studio
cargo run -- launch-app Chrome
cargo run -- preview-drawer out.bmp --tab=2 --list vis   # render a frame
cargo run -- preview-menubar bar.bmp --open Google Chrome
cargo run -- preview-panel cc.bmp control-center   # or sound, network, battery, clock
```

Logs are in `%LOCALAPPDATA%\Andril\andril.log` (the previous run's log is kept
next to it as `andril.previous.log`).

## How the taskbar is replaced

Explorer keeps running; it still owns the desktop, Start and the Win-key
shortcuts, except the Windows key on its own and Win+Space, which a
keyboard hook (`src/platform/keyboard.rs`) turns into Andril's shortcuts.
Andril does two reversible things to its taskbar: switches it to
auto-hide so it reserves no screen space, and hides its windows, re-hiding
them the moment Explorer shows them again. Nothing is patched or injected into Explorer,
and the taskbar's registry settings are never touched. See `src/platform/taskbar.rs`.

The taskbar comes back on every exit path:

| Exit                          | Restored by                              |
| ----------------------------- | ---------------------------------------- |
| Quit, `andril quit`, sign-out | `Suppressor` (on drop / session end)     |
| Panic                         | the panic hook in `main.rs`              |
| Crash or kill                 | the guardian process (`src/guardian.rs`) |
| Anything else                 | `andril restore`, or restart Explorer    |

## Architecture

```
main.rs        entry point, command dispatch, panic hook
app.rs         owns every component; routes events to them
apps.rs        which windows are apps, how they group, clicks  (pure)
shelf.rs       what the dock contains, in order                (pure)
hotkeys.rs     the Windows-key shortcuts                      (pure)
menubar/
  mod.rs       menu bar controller: readings, visibility, painting
  panel.rs     the drop-down panels: glass, painting, clicks and drags
  sheet.rs     what each panel contains and where             (pure)
  calendar.rs  the month under the clock                      (pure)
  layout.rs    where the items go; the clock's date order     (pure)
  status.rs    network/sound/battery states and their icons   (pure)
  power.rs     sleep, restart, shut down: wording             (pure)
  settings.rs  always shown or auto-hide
launcher/
  mod.rs       Apps window controller: state, input, loading
  catalog.rs   which entries are apps; dock identities        (pure)
  category.rs  the category tabs                              (pure)
  search.rs    ranking names against typed text               (pure)
  layout.rs    panel geometry, scrolling, arrow keys          (pure)
  view.rs      drawing the panel
pins.rs        apps kept in the dock, saved to disk
menu.rs        an app icon's right-click menu                  (pure)
dock/
  mod.rs       dock controller: window, painting, icon cache
  autohide.rs  when the dock is on screen                      (pure)
  layout.rs    where the dock and its icons go                 (pure)
render.rs      CPU canvas: premultiplied bitmap, shapes, blur  (pure)
glass.rs       frosted glass behind the Apps window and panels (pure)
geometry.rs    Point / Size / Rect                             (pure)
platform/      everything that talks to Windows
  window.rs    the dock window, the message loop, `Event`
  taskbar.rs   suppressing and restoring Explorer's taskbar
  toplevel.rs  enumerating, identifying and activating windows
  icon.rs      app icons via the shell
  monitor.rs   display bounds and scale
  process.rs   DPI/COM setup, single instance, process waits
  shell.rs     asking Explorer to do things (reveal a file, open Start)
  catalog.rs   the registered app list; launching an entry
  drawer.rs    the Apps window; copying the screen behind it
  keyboard.rs  the keyboard hook behind the shortcuts
  menubar.rs   the menu bar window; reserving its screen strip
  status.rs    clock, calendar and name readings
  system.rs    network, sound, Wi-Fi, radios, brightness: read and set
  panel.rs     the window the menu bar's panels drop down in
  session.rs   sleep, restart, shut down, lock, log out
  text.rs      text rendered to coverage masks via GDI
  autostart.rs the sign-in registration (HKCU Run value)
guardian.rs    restores the taskbar if the main process dies
logging.rs     file logger
cli.rs         argument parsing                                (pure)
```

Rules that keep it maintainable:

1. **`unsafe` lives only in `platform/`.** It is denied crate-wide in
   `Cargo.toml` and re-allowed on that one module. Every `unsafe` block has a
   `SAFETY:` comment; clippy enforces this.
2. **`platform` reports facts and carries out requests; it does not decide.**
   Which windows count as apps, when the dock shows and where things go are
   decided in the pure modules, which is why they can be unit tested without
   a desktop.
3. **One thread, one event stream.** Every Windows message becomes an
   `Event` in `platform/window.rs` and reaches `App::handle`. Nothing above
   that file sees a window message.
4. **Event-driven, with a slow reconcile.** Shell hooks and a WinEvent hook
   drive updates; a one-second timer re-asserts the same state so a missed
   notification heals itself.

## Checks

```
cargo fmt --check
cargo clippy --all-targets
cargo test
```

## Not built yet

- Direct display of pinned tray icons in the top bar
- Notifications inside Andril (Windows only lets packaged apps read them)
- Bluetooth device lists and Now Playing in Control Center
- Dragging apps into, around and out of the dock
- Magnification, hover labels, attention bounce
- Jump lists, window previews
- Multiple monitors (the dock lives on the primary display)
- GPU compositing; the dock is currently drawn on the CPU and slid with a
  timer, behind the `Window::present` / `move_to` boundary
