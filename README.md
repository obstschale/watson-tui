# 🕐 Watson TUI

A terminal dashboard for [Watson](https://github.com/jazzband/Watson) – the CLI time tracking tool. Built with [Ratatui](https://ratatui.rs/).

## Features

- **Overview panel** — total frames, total hours, current week & month
- **Bar chart** — hours per day for the last 7 days
- **Project table** — all projects sorted by tracked hours
- **Auto-reload** — dashboard updates automatically when Watson data changes

## Requirements

- [Rust](https://www.rust-lang.org/tools/install) (1.85+)
- [Watson](https://github.com/jazzband/Watson) installed and configured

## Build & Run

```bash
# Clone the repository
git clone https://github.com/your-user/watson-tui.git
cd watson-tui

# Run directly
cargo run --release

# Or build and run the binary
cargo build --release
./target/release/watson-tui
```

## Usage

Launch the TUI and it will automatically read your Watson frames from the default location:

| OS    | Path                                          |
|-------|-----------------------------------------------|
| macOS | `~/Library/Application Support/watson/frames` |
| Linux | `~/.config/watson/frames`                     |

The dashboard updates live — start or stop a timer in another terminal and see the changes instantly:

```bash
watson start MyProject +tag1
watson stop
```

### Keybindings

| Key       | Action |
|-----------|--------|
| `q` / `Esc` | Quit   |

## License

MIT
