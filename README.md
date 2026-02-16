# 🕐 Watson TUI

A terminal dashboard for [Watson](https://github.com/jazzband/Watson) – the CLI time tracking tool. Built with [Ratatui](https://ratatui.rs/).

## Features

- **Overview panel** — total frames, total hours, current week & month
- **Bar chart** — hours per day for the last 7 days
- **Project table** — all projects sorted by tracked hours
- **Timeframe selection** — switch between day, week, and month views
- **Live timer** — shows the currently running Watson timer with elapsed time
- **Quick Start presets** — define project+tag presets in a config file, start timers with a keypress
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

| Key            | Action                          |
|----------------|---------------------------------|
| `d` / `1`      | Day view                        |
| `w` / `2`      | Week view                       |
| `m` / `3`      | Month view                      |
| `↑` / `k`      | Select previous preset          |
| `↓` / `j`      | Select next preset              |
| `Enter`        | Start timer with selected preset|
| `s`            | Stop current timer              |
| `q` / `Esc`    | Quit                            |

### Quick Start Presets

Define your project presets in a `presets.toml` file. The TUI looks for it in these locations (first match wins):

1. Next to the executable
2. Current working directory
3. `~/.config/watson-tui/presets.toml`

```toml
[[preset]]
project = "CS"
tags = []

[[preset]]
project = "CS"
tags = ["meeting"]

[[preset]]
project = "DEV"
tags = ["coding"]
```

Select a preset with `↑`/`↓` and press `Enter` to start a Watson timer.

## License

MIT
