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

- Click an app to bring its visible windows forward with the most recently used
  one focused. Click a closed app to open it.
- Right-click an app to select a window by title or choose **Show All Windows**
  for a visual overview. Use the arrow keys and Enter to choose a window, and
  Escape to dismiss the overview.
- **New Window** opens a browser window for Chrome, Edge and Firefox.
  **Open Another** requests a launch for other apps, which may reuse an existing window.
- Minimised windows are grouped under their app icon. Right-click the icon
  to restore a specific window. If all of the app's windows are minimised,
  clicking its icon restores the most recently active one.
- The grid button on the left opens Start. Right-click it to quit Andril.

Kept apps are saved in `%APPDATA%\Andril\pins.txt`.

Logs are in `%LOCALAPPDATA%\Andril\andril.log` (the previous run's log is kept
next to it as `andril.previous.log`).

## How the taskbar is replaced

Explorer keeps running; it still owns the desktop, Start and the Win-key
shortcuts. Andril does two reversible things to its taskbar: switches it to
auto-hide so it reserves no screen space, and hides its windows, re-hiding
them the moment Explorer shows them again. Nothing is patched or injected,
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
pins.rs        apps kept in the dock, saved to disk
menu.rs        an app icon's right-click menu                  (pure)
dock/
  mod.rs       dock controller: window, painting, icon cache
  autohide.rs  when the dock is on screen                      (pure)
  layout.rs    where the dock and its icons go                 (pure)
render.rs      CPU canvas: premultiplied bitmap + primitives   (pure)
geometry.rs    Point / Size / Rect                             (pure)
platform/      everything that talks to Windows
  window.rs    the dock window, the message loop, `Event`
  taskbar.rs   suppressing and restoring Explorer's taskbar
  toplevel.rs  enumerating, identifying and activating windows
  icon.rs      app icons via the shell
  monitor.rs   display bounds and scale
  process.rs   DPI/COM setup, single instance, process waits
  shell.rs     asking Explorer to do things (open Start)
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

- The top-right status surface: clock, volume, battery, network, notifications
- Magnification, hover labels, attention bounce
- Tray icons, jump lists, window previews
- Multiple monitors (the dock lives on the primary display)
- GPU compositing; the dock is currently drawn on the CPU and slid with a
  timer, behind the `Window::present` / `move_to` boundary
