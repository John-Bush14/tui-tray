# TUI-TRAY

Simple script to easily give a TUI its own system tray entry and background process.

## CLI Usage
```bash
tui-tray [OPTIONS] [..TUI_COMMAND]
```

### Options
| Option | Description |
|--------|-------------|
| `--name` | Name of the tray entry |
| `--icon` | Path to the icon file |
| `--terminal` | Terminal emulator to use |
| `--open` | Opens the TUI if not yet opened |

## Tray entry behaviour
Left-clicking will toggle the TUI window showing or hiding and right-clicking will show a menu with the option to quit the background process.
