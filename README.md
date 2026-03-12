# 🕐 Watson TUI

> **⚠️ Disclaimer:** This entire project is vibe coded. If you're not comfortable using vibe-coded applications, you should not install or use this. This is a private side project — the code is simply shared for interested users. Use at your own risk.

A terminal dashboard for [Watson](https://github.com/jazzband/Watson) – the CLI time tracking tool. Built with [Ratatui](https://ratatui.rs/).

![Screenshot](assets/screenshot.png)

## Features

- **Overview panel** — total frames, total hours, current day, week & month, goal progress bar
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

| Key            | Action                           |
|----------------|----------------------------------|
| `d` / `1`      | Day view                         |
| `w` / `2`      | Week view                        |
| `m` / `3`      | Month view                       |
| `←` / `h`      | Previous time period             |
| `→` / `l`      | Next time period                 |
| `t`            | Jump to today                    |
| `Tab`          | Next pane                        |
| `Shift+Tab`    | Previous pane                    |
| `↑` / `k`      | Navigate up in focused pane      |
| `↓` / `j`      | Navigate down in focused pane    |
| `Enter`        | Select / start timer with preset |
| `s`            | Stop current timer               |
| `?`            | Toggle help screen               |
| `q` / `Esc`    | Quit                             |

### Quick Start Presets

Define your project presets in `~/.config/watson-tui/presets.json`:

```json
{
  "presets": [
    { "project": "CS", "tags": [] },
    { "project": "CS", "tags": ["meeting"] },
    { "project": "DEV", "tags": ["coding"] }
  ],
  "daily_goal_hours": 8,
  "weekly_goal_hours": 40
}
```

Select a preset with `↑`/`↓` and press `Enter` to start a Watson timer.

The `daily_goal_hours` and `weekly_goal_hours` values configure the goal progress bar shown in the Overview panel. Both are optional and default to 8h/day and 40h/week.

## License

MIT
