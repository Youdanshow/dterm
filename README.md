# dterm

A simple terminal multiplexer with tabs and split panes, written in Rust.

dterm runs several shells inside one terminal, on Linux and Windows. There is
no prefix key and no configuration file: every action is a direct shortcut, and
the mouse works for selecting, scrolling and pasting.

## Features

- Tabs and split panes, with automatic or explicit split direction
- Focus movement with `Alt+Arrows`, continuing into the neighbouring tab
- Pane resizing and zoom
- Mouse selection, copied to the system clipboard on release
- 10,000 lines of scrollback per pane
- New panes open in the working directory of the focused pane (Linux)
- A pane closes when its shell exits, and dterm quits with the last pane
- Mouse events are passed through to programs that ask for them (vim, htop, ...)

## Install

### Linux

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

dterm runs on Windows 10 (1809 or later) and Windows 11. The exe is standalone:
copy it anywhere on your `PATH` and run it from Windows Terminal.

Build it on Windows with a Rust toolchain:

```sh
cargo build --release   # build target\release\dterm.exe
```

Or cross-compile it from Linux:

```sh
rustup target add x86_64-pc-windows-gnu
sudo apt install mingw-w64
make windows            # build target/windows/dterm-<version>-x86_64.exe
```

## Usage

```sh
dterm
```

dterm starts your shell in a single pane. Run `dterm --help` for the key list,
or `dterm -v` for the version.

The shell is chosen in this order:

- `DTERM_SHELL`, if set (for example `DTERM_SHELL=cmd.exe`)
- Linux: `$SHELL`, then `/bin/sh`
- Windows: `pwsh.exe`, then `powershell.exe`, then `%COMSPEC%`

Typing `exit` (or `Ctrl+D` on Linux) closes the pane. dterm quits when the last
pane is closed.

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

Windows has no primary selection, so `Shift+Insert` and middle click paste the
clipboard there.

## Clipboard support

On Linux, copying uses OSC 52 through the host terminal, which also works over
SSH when the terminal allows it. For pasting, and as a second path for copying,
dterm uses whichever of these helpers is installed:

- Wayland: `wl-clipboard` (`wl-copy` / `wl-paste`)
- X11: `xclip` or `xsel`

On Windows there is nothing to install: dterm reads and writes the system
clipboard directly.

## Notes

- Panes run with `TERM=xterm-256color` and `COLORTERM=truecolor`. `DTERM=1` is
  set so shells and scripts can detect that they are running inside dterm.
- On Linux, telling `Ctrl+Shift+C` apart from `Ctrl+C` requires a host terminal
  that supports the kitty keyboard protocol (kitty, foot, WezTerm, Alacritty,
  ...).
- On Windows, new panes open in the directory dterm was started from, not in
  the directory of the focused pane.

## Development

```sh
cargo run       # debug build
make test       # run the tests
make deb        # Debian package
make windows    # Windows exe (cross-compiled)
make clean
```

## License

MIT
