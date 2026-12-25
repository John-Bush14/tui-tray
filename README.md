# TUI-TRAY

Simple program to easily give a TUI its own system tray entry and background process.

## Installation
```bash
git clone https://github.com/John-Bush14/tui-tray.git
cd tui-tray
cargo install --path .
```

## CLI Usage
```bash
tui-tray [OPTIONS] [..TUI_COMMAND]
```

### Options
| Option | Description |
|--------|-------------|
| `--name` | Name of the tray entry |
| `--icon` | Path to the logo image file |
| `--terminal` | Terminal emulator to use |
| `--open` | Opens the TUI if not yet opened |
| `--keep-draining` | Keeps reading from the TUI even if it's closed |

## Tray entry behaviour
Left-clicking will toggle the TUI window showing or hiding and right-clicking will show a menu with the option to quit the background process.

Closing the TUI with for example ctrl+c will also close the tray entry, but closing the terminal will not close the background process or tray entry.
