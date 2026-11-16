# dterm

A simple terminal multiplexer with tabs and split panes, written in Rust.

dterm runs several shells inside one terminal. There is no prefix key and no
configuration file: every action is a direct shortcut, and the mouse works for
selecting, scrolling and pasting.

## Features

- Tabs and split panes, with automatic or explicit split direction
- Focus movement with `Alt+Arrows`, continuing into the neighbouring tab
- Pane resizing and zoom
- Mouse selection, copied to the system clipboard on release
- 10,000 lines of scrollback per pane
- New panes open in the working directory of the focused pane
- Mouse events are passed through to programs that ask for them (vim, htop, ...)

## Install

Requires a Rust toolchain (`cargo`) and `make`.

```sh
make                # build target/release/dterm
sudo make install   # install to /usr/local/bin (override with PREFIX=...)
```

Or build a Debian package:

```sh
make deb
sudo apt install ./target/deb/dterm_*.deb
```

`sudo make uninstall` removes the installed binary.

### Windows

dterm also runs on Windows 10 (1809 or later) and Windows 11. The exe is
standalone: copy it anywhere on your `PATH` and run it from Windows Terminal.
To cross-compile it from Linux:

```sh
rustup target add x86_64-pc-windows-gnu
sudo apt install mingw-w64
make windows        # build target/windows/dterm-<version>-x86_64.exe
```

On Windows, panes run PowerShell (`pwsh.exe` if installed, else
`powershell.exe`, else `%COMSPEC%`), copy and paste use the
Windows clipboard directly, and new panes open in the directory dterm was
started from.

## Usage

```sh
dterm
```

dterm starts your `$SHELL` (falling back to `/bin/sh`; PowerShell on Windows)
in a single pane. Set `DTERM_SHELL` to run a different shell. Run
`dterm --help` for the key list, or `dterm -v` for the version.

### Tabs

| Key                       | Action                                               |
| ------------------------- | ---------------------------------------------------- |
| `Ctrl+T`                  | New tab                                              |
| `Alt+1`..`Alt+9`          | Go to tab N                                          |
| `Ctrl+PgUp` / `Ctrl+PgDn` | Previous / next tab (also `Alt+PgUp` / `Alt+PgDn`)   |

### Panes

| Key                | Action                                                    |
| ------------------ | --------------------------------------------------------- |
| `Ctrl+N`           | Split the focused pane (direction chosen automatically)   |
| `Alt+R` / `Alt+D`  | Split to the right / downwards                            |
| `Alt+Arrows`       | Move focus between panes (continues into the next tab)    |
| `Alt+Shift+Arrows` | Resize the focused pane                                   |
| `Alt+Z`            | Zoom the focused pane (toggle)                            |
| `Alt+W`            | Close the focused pane                                    |

### Clipboard and scrollback

| Key / mouse                 | Action                                                 |
| --------------------------- | ------------------------------------------------------ |
| Mouse drag                  | Select text (copied when the button is released)       |
| `Ctrl+Shift+C`              | Copy the selection                                     |
| `Ctrl+Shift+V`              | Paste the clipboard                                    |
| `Shift+Insert`              | Paste the primary selection                            |
| Middle click                | Paste the primary selection                            |
| Mouse wheel                 | Scroll back                                            |
| `Shift+PgUp` / `Shift+PgDn` | Scroll back half a page                                |
| `Shift`+mouse               | Bypass dterm and use the host terminal's own selection |

`Ctrl+Q` quits dterm.

## Clipboard support

Copying uses OSC 52 through the host terminal, which also works over SSH when
the terminal allows it. For pasting, and as a second path for copying, dterm
uses whichever of these helpers is installed:

- Wayland: `wl-clipboard` (`wl-copy` / `wl-paste`)
- X11: `xclip` or `xsel`
- Windows: nothing to install, the system clipboard is used directly

## Notes

- Panes run with `TERM=xterm-256color` and `COLORTERM=truecolor`. `DTERM=1` is
  set so shells and scripts can detect that they are running inside dterm.
- Telling `Ctrl+Shift+C` apart from `Ctrl+C` requires a host terminal that
  supports the kitty keyboard protocol (kitty, foot, WezTerm, Alacritty, ...).

## Development

```sh
cargo run     # debug build
make test     # run the tests
make clean
```

## License

MIT
