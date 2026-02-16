use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Timelike};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use notify::{EventKind, RecursiveMode, Watcher};
use ratatui::prelude::*;
use ratatui::widgets::*;

#[derive(Debug, Clone)]
struct Frame {
    start: DateTime<Local>,
    stop: DateTime<Local>,
    project: String,
    tags: Vec<String>,
}

impl Frame {
    fn duration_hours(&self) -> f64 {
        (self.stop - self.start).num_seconds() as f64 / 3600.0
    }
}

fn watson_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        dirs::home_dir()
            .unwrap()
            .join("Library/Application Support/watson")
    } else {
        dirs::config_dir().unwrap().join("watson")
    }
}

fn watson_frames_path() -> PathBuf {
    watson_dir().join("frames")
}

#[derive(Debug, Clone)]
struct CurrentTimer {
    project: String,
    start: DateTime<Local>,
    tags: Vec<String>,
}

fn load_current_timer() -> Option<CurrentTimer> {
    let path = watson_dir().join("state");
    let data = fs::read_to_string(&path).ok()?;
    let state: serde_json::Value = serde_json::from_str(&data).ok()?;
    let project = state.get("project")?.as_str()?.to_string();
    let start_ts = state.get("start")?.as_i64()?;
    let tags = state
        .get("tags")?
        .as_array()?
        .iter()
        .filter_map(|t| t.as_str().map(String::from))
        .collect();
    Some(CurrentTimer {
        project,
        start: Local.timestamp_opt(start_ts, 0).single()?,
        tags,
    })
}

fn load_frames() -> Vec<Frame> {
    let path = watson_frames_path();
    let data = fs::read_to_string(&path).unwrap_or_else(|_| "[]".to_string());
    let raw: Vec<serde_json::Value> = serde_json::from_str(&data).unwrap_or_default();

    raw.iter()
        .filter_map(|entry| {
            let arr = entry.as_array()?;
            let start_ts = arr.first()?.as_i64()?;
            let stop_ts = arr.get(1)?.as_i64()?;
            let project = arr.get(2)?.as_str()?.to_string();
            let tags = arr
                .get(4)?
                .as_array()?
                .iter()
                .filter_map(|t| t.as_str().map(String::from))
                .collect();

            Some(Frame {
                start: Local.timestamp_opt(start_ts, 0).single()?,
                stop: Local.timestamp_opt(stop_ts, 0).single()?,
                project,
                tags,
            })
        })
        .collect()
}

#[derive(Debug, Clone, serde::Deserialize)]
struct Preset {
    project: String,
    #[serde(default)]
    tags: Vec<String>,
}

impl Preset {
    fn display(&self) -> String {
        if self.tags.is_empty() {
            self.project.clone()
        } else {
            format!("{} +{}", self.project, self.tags.join(" +"))
        }
    }

    fn start(&self) {
        let mut cmd = Command::new("watson");
        cmd.arg("start").arg(&self.project);
        for tag in &self.tags {
            cmd.arg(format!("+{}", tag));
        }
        let _ = cmd.output();
    }
}

#[derive(Debug, serde::Deserialize)]
struct PresetsConfig {
    #[serde(default)]
    preset: Vec<Preset>,
}

fn load_presets() -> Vec<Preset> {
    let path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("presets.toml")))
        .unwrap_or_else(|| PathBuf::from("presets.toml"));

    // Try next to executable first, then current directory
    let candidates = [
        path.clone(),
        PathBuf::from("presets.toml"),
        dirs::home_dir()
            .map(|h| h.join(".config/watson-tui/presets.toml"))
            .unwrap_or_default(),
    ];

    for candidate in &candidates {
        if let Ok(data) = fs::read_to_string(candidate) {
            if let Ok(config) = toml::from_str::<PresetsConfig>(&data) {
                return config.preset;
            }
        }
    }
    Vec::new()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TimeFrame {
    Day,
    Week,
    Month,
}

impl TimeFrame {
    fn label(&self) -> &str {
        match self {
            TimeFrame::Day => "Day",
            TimeFrame::Week => "Week",
            TimeFrame::Month => "Month",
        }
    }

    fn date_range(&self) -> (NaiveDate, NaiveDate) {
        let today = Local::now().date_naive();
        match self {
            TimeFrame::Day => (today, today),
            TimeFrame::Week => {
                let days_since_monday = today.weekday().num_days_from_monday();
                let start = today - chrono::Duration::days(days_since_monday as i64);
                (start, today)
            }
            TimeFrame::Month => {
                let start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap();
                (start, today)
            }
        }
    }
}

struct App {
    frames: Vec<Frame>,
    timeframe: TimeFrame,
    presets: Vec<Preset>,
    preset_selected: usize,
}

impl App {
    fn new() -> Self {
        Self {
            frames: load_frames(),
            timeframe: TimeFrame::Week,
            presets: load_presets(),
            preset_selected: 0,
        }
    }

    fn reload(&mut self) {
        self.frames = load_frames();
    }

    fn preset_up(&mut self) {
        if !self.presets.is_empty() && self.preset_selected > 0 {
            self.preset_selected -= 1;
        }
    }

    fn preset_down(&mut self) {
        if !self.presets.is_empty() && self.preset_selected < self.presets.len() - 1 {
            self.preset_selected += 1;
        }
    }

    fn start_selected_preset(&self) {
        if let Some(preset) = self.presets.get(self.preset_selected) {
            preset.start();
        }
    }

    fn stop_timer(&self) {
        let _ = Command::new("watson").arg("stop").output();
    }

    fn filtered_frames(&self) -> Vec<&Frame> {
        let (start, end) = self.timeframe.date_range();
        self.frames
            .iter()
            .filter(|f| {
                let d = f.start.date_naive();
                d >= start && d <= end
            })
            .collect()
    }

    fn filtered_hours(&self) -> f64 {
        self.filtered_frames().iter().map(|f| f.duration_hours()).sum()
    }

    fn filtered_frame_count(&self) -> usize {
        self.filtered_frames().len()
    }

    fn hours_by_project(&self) -> Vec<(String, f64)> {
        let mut map: HashMap<String, f64> = HashMap::new();
        for f in self.filtered_frames() {
            *map.entry(f.project.clone()).or_default() += f.duration_hours();
        }
        let mut sorted: Vec<_> = map.into_iter().collect();
        sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        sorted
    }

    fn chart_data(&self) -> Vec<(String, f64)> {
        let (start, end) = self.timeframe.date_range();
        let now = Local::now();
        let current_timer = load_current_timer();

        if self.timeframe == TimeFrame::Day {
            let today = start;
            let mut result = Vec::new();
            for hour in 6..21 {
                let label = format!("{:02}h", hour);
                let mut hours: f64 = self
                    .frames
                    .iter()
                    .filter(|f| f.start.date_naive() == today && f.start.hour() == hour)
                    .map(|f| f.duration_hours())
                    .sum();
                if let Some(ref t) = current_timer {
                    if t.start.date_naive() == today && t.start.hour() == hour {
                        hours += (now - t.start).num_seconds() as f64 / 3600.0;
                    }
                }
                result.push((label, hours));
            }
            return result;
        }

        let mut result = Vec::new();
        let mut day = start;
        while day <= end {
            let label = day.format("%a %d.%m").to_string();
            let mut hours: f64 = self
                .frames
                .iter()
                .filter(|f| f.start.date_naive() == day)
                .map(|f| f.duration_hours())
                .sum();
            if let Some(ref t) = current_timer {
                if t.start.date_naive() == day {
                    hours += (now - t.start).num_seconds() as f64 / 3600.0;
                }
            }
            result.push((label, hours));
            day += chrono::Duration::days(1);
        }
        result
    }

    fn this_week_hours(&self) -> f64 {
        let now = Local::now();
        let week = now.iso_week().week();
        let year = now.year();
        self.frames
            .iter()
            .filter(|f| f.start.iso_week().week() == week && f.start.year() == year)
            .map(|f| f.duration_hours())
            .sum()
    }

    fn this_month_hours(&self) -> f64 {
        let now = Local::now();
        self.frames
            .iter()
            .filter(|f| f.start.month() == now.month() && f.start.year() == now.year())
            .map(|f| f.duration_hours())
            .sum()
    }
}

fn main() -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();

    // File watcher: set flag when Watson frames file changes
    let changed = Arc::new(AtomicBool::new(false));
    let changed_tx = Arc::clone(&changed);
    let mut watcher = notify::recommended_watcher(move |res: Result<notify::Event, _>| {
        if let Ok(ev) = res {
            if matches!(ev.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                changed_tx.store(true, Ordering::Relaxed);
            }
        }
    })
    .expect("Failed to create file watcher");

    let frames_path = watson_frames_path();
    let watch_dir = frames_path.parent().unwrap();
    watcher
        .watch(watch_dir, RecursiveMode::NonRecursive)
        .expect("Failed to watch Watson data directory");

    loop {
        // Reload data if file changed
        if changed.swap(false, Ordering::Relaxed) {
            app.reload();
        }

        terminal.draw(|frame| ui(frame, &app))?;

        if event::poll(Duration::from_millis(250))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    match key.code {
                        KeyCode::Char('q') | KeyCode::Esc => break,
                        KeyCode::Char('d') | KeyCode::Char('1') => {
                            app.timeframe = TimeFrame::Day;
                        }
                        KeyCode::Char('w') | KeyCode::Char('2') => {
                            app.timeframe = TimeFrame::Week;
                        }
                        KeyCode::Char('m') | KeyCode::Char('3') => {
                            app.timeframe = TimeFrame::Month;
                        }
                        KeyCode::Left | KeyCode::Char('h') => {
                            app.timeframe = match app.timeframe {
                                TimeFrame::Week => TimeFrame::Day,
                                TimeFrame::Month => TimeFrame::Week,
                                TimeFrame::Day => TimeFrame::Day,
                            };
                        }
                        KeyCode::Right | KeyCode::Char('l') => {
                            app.timeframe = match app.timeframe {
                                TimeFrame::Day => TimeFrame::Week,
                                TimeFrame::Week => TimeFrame::Month,
                                TimeFrame::Month => TimeFrame::Month,
                            };
                        }
                        KeyCode::Up | KeyCode::Char('k') => app.preset_up(),
                        KeyCode::Down | KeyCode::Char('j') => app.preset_down(),
                        KeyCode::Enter => app.start_selected_preset(),
                        KeyCode::Char('s') => app.stop_timer(),
                        _ => {}
                    }
                }
            }
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    Ok(())
}

fn ui(frame: &mut ratatui::Frame, app: &App) {
    let area = frame.area();

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(area);

    // Title bar with current timer
    let timer = load_current_timer();
    let title_block = Block::default()
        .title(" 🕐 Watson TUI ")
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

    // Weekly total including running timer
    let running_hours = timer
        .as_ref()
        .map(|t| (Local::now() - t.start).num_seconds() as f64 / 3600.0)
        .unwrap_or(0.0);
    let week_total = app.this_week_hours() + running_hours;
    let week_h = week_total as u32;
    let week_m = ((week_total - week_h as f64) * 60.0).round() as u32;
    let week_span = Span::styled(
        format!("  Week: {:02}:{:02} ", week_h, week_m),
        Style::default().fg(Color::Yellow).bold(),
    );

    if let Some(ref t) = timer {
        let elapsed = Local::now() - t.start;
        let h = elapsed.num_hours();
        let m = elapsed.num_minutes() % 60;
        let s = elapsed.num_seconds() % 60;
        let tags_str = if t.tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", t.tags.join(", "))
        };
        let timer_line = Line::from(vec![
            Span::raw(" "),
            Span::styled("● ", Style::default().fg(Color::Green)),
            Span::styled(&t.project, Style::default().fg(Color::White).bold()),
            Span::styled(tags_str, Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("  {:02}:{:02}:{:02}", h, m, s),
                Style::default().fg(Color::Green).bold(),
            ),
            Span::styled("  │", Style::default().fg(Color::DarkGray)),
            week_span,
        ]);
        let timer_widget = Paragraph::new(timer_line).block(title_block);
        frame.render_widget(timer_widget, outer[0]);
    } else {
        let idle_line = Line::from(vec![
            Span::raw(" "),
            Span::styled("○ ", Style::default().fg(Color::DarkGray)),
            Span::styled("No timer running", Style::default().fg(Color::DarkGray)),
            Span::styled("  │", Style::default().fg(Color::DarkGray)),
            week_span,
        ]);
        let idle_widget = Paragraph::new(idle_line).block(title_block);
        frame.render_widget(idle_widget, outer[0]);
    }

    // Timeframe selector
    render_timeframe_selector(frame, outer[1], app);

    // Main content: left (stats + bar chart) | right (project list)
    let main_layout = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
        .split(outer[2]);

    let left_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(7), Constraint::Min(0)])
        .split(main_layout[0]);

    // Stats box
    render_stats(frame, left_layout[0], app);

    // Bar chart
    render_daily_chart(frame, left_layout[1], app);

    // Right panel: projects + presets
    let right_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_layout[1]);

    render_project_list(frame, right_layout[0], app);
    render_presets(frame, right_layout[1], app);

    // Footer
    let footer = Paragraph::new(" [←/→] Timeframe  [d] Day  [w] Week  [m] Month  [↑/↓] Select  [Enter] Start  [s] Stop  [q] Quit")
        .style(Style::default().fg(Color::DarkGray));
    frame.render_widget(footer, outer[3]);
}

fn render_timeframe_selector(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let options = [TimeFrame::Day, TimeFrame::Week, TimeFrame::Month];
    let spans: Vec<Span> = options
        .iter()
        .flat_map(|tf| {
            let (style, key) = if *tf == app.timeframe {
                (
                    Style::default().fg(Color::Black).bg(Color::Cyan).bold(),
                    Style::default().fg(Color::Black).bg(Color::Cyan),
                )
            } else {
                (
                    Style::default().fg(Color::Gray),
                    Style::default().fg(Color::DarkGray),
                )
            };
            let k = match tf {
                TimeFrame::Day => "d",
                TimeFrame::Week => "w",
                TimeFrame::Month => "m",
            };
            vec![
                Span::styled(format!(" [{}] ", k), key),
                Span::styled(format!("{} ", tf.label()), style),
                Span::raw(" "),
            ]
        })
        .collect();

    let (start, end) = app.timeframe.date_range();
    let range_label = if start == end {
        start.format("%d.%m.%Y").to_string()
    } else {
        format!("{} – {}", start.format("%d.%m.%Y"), end.format("%d.%m.%Y"))
    };

    let mut all_spans = vec![Span::raw(" ")];
    all_spans.extend(spans);
    all_spans.push(Span::styled(
        format!("  │  {}", range_label),
        Style::default().fg(Color::DarkGray),
    ));

    let selector = Paragraph::new(Line::from(all_spans));
    frame.render_widget(selector, area);
}

fn render_stats(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let block = Block::default()
        .title(" Overview ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let text = vec![
        Line::from(vec![
            Span::styled("Period:         ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{} – {} Frames, {:.1}h", app.timeframe.label(), app.filtered_frame_count(), app.filtered_hours()),
                Style::default().fg(Color::White).bold(),
            ),
        ]),
        Line::from(vec![
            Span::styled("Total frames:   ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{}", app.frames.len()),
                Style::default().fg(Color::White).bold(),
            ),
        ]),
        Line::from(vec![
            Span::styled("This week:      ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{:.1}h", app.this_week_hours()),
                Style::default().fg(Color::Green).bold(),
            ),
        ]),
        Line::from(vec![
            Span::styled("This month:     ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{:.1}h", app.this_month_hours()),
                Style::default().fg(Color::Cyan).bold(),
            ),
        ]),
    ];

    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: true });
    frame.render_widget(paragraph, area);
}

fn render_daily_chart(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let data = app.chart_data();

    let chart_title = match app.timeframe {
        TimeFrame::Day => " Today ",
        TimeFrame::Week => " This Week ",
        TimeFrame::Month => " This Month ",
    };

    // Outer block for the whole chart area
    let outer_block = Block::default()
        .title(chart_title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Magenta));
    let inner = outer_block.inner(area);
    frame.render_widget(outer_block, area);

    if inner.width < 6 || inner.height < 4 {
        return;
    }

    // Y-axis label column (4 chars wide: "10h│")
    let y_axis_width: u16 = 4;
    let chart_area = Rect::new(
        inner.x + y_axis_width,
        inner.y,
        inner.width.saturating_sub(y_axis_width),
        inner.height,
    );

    // Determine max value for scaling (at least 8h so the target line is visible)
    let max_hours: f64 = data
        .iter()
        .map(|(_, h)| *h)
        .fold(8.0f64, f64::max)
        .ceil();

    let bar_data: Vec<Bar> = data
        .iter()
        .map(|(label, hours)| {
            Bar::default()
                .label(Line::from(label.clone()))
                .value((*hours * 10.0) as u64)
                .text_value(format!("{:.1}h", hours))
                .style(Style::default().fg(Color::Cyan))
        })
        .collect();

    let bar_width = match app.timeframe {
        TimeFrame::Day => 5,
        TimeFrame::Week => 9,
        TimeFrame::Month => 5,
    };

    let max_value = (max_hours * 10.0) as u64;

    let bar_chart = BarChart::default()
        .data(BarGroup::default().bars(&bar_data))
        .bar_width(bar_width)
        .bar_gap(1)
        .max(max_value)
        .value_style(Style::default().fg(Color::White).bold())
        .label_style(Style::default().fg(Color::Gray));

    frame.render_widget(bar_chart, chart_area);

    // The bar chart reserves 1 row for labels at the bottom and 1 row for values at the top
    // The actual bar area is the rows in between
    let bar_area_top = chart_area.y;
    let bar_area_bottom = chart_area.y + chart_area.height.saturating_sub(2);
    let bar_area_height = bar_area_bottom.saturating_sub(bar_area_top);

    if bar_area_height == 0 {
        return;
    }

    let buf = frame.buffer_mut();

    // Draw y-axis labels
    let y_axis_x = inner.x;
    let step = if max_hours <= 10.0 { 2.0 } else { 4.0 };
    let mut h = 0.0;
    while h <= max_hours {
        let frac = h / max_hours;
        let y = bar_area_bottom - (frac * bar_area_height as f64).round() as u16;
        if y >= bar_area_top && y <= bar_area_bottom {
            let label = format!("{:>2}h", h as u32);
            for (ci, ch) in label.chars().enumerate() {
                let x = y_axis_x + ci as u16;
                if x < y_axis_x + y_axis_width - 1 {
                    buf[(x, y)]
                        .set_char(ch)
                        .set_style(Style::default().fg(Color::DarkGray));
                }
            }
            buf[(y_axis_x + y_axis_width - 1, y)]
                .set_char('┤')
                .set_style(Style::default().fg(Color::DarkGray));
        }
        h += step;
    }

    // Draw vertical axis line
    for y in bar_area_top..=bar_area_bottom {
        let x = y_axis_x + y_axis_width - 1;
        if buf[(x, y)].symbol() == " " {
            buf[(x, y)]
                .set_char('│')
                .set_style(Style::default().fg(Color::DarkGray));
        }
    }

    // Draw dashed 8h target line
    let target_hours = 8.0;
    if target_hours <= max_hours {
        let frac = target_hours / max_hours;
        let target_y = bar_area_bottom - (frac * bar_area_height as f64).round() as u16;
        if target_y >= bar_area_top && target_y <= bar_area_bottom {
            for x in chart_area.x..(chart_area.x + chart_area.width) {
                let cell = &buf[(x, target_y)];
                if cell.symbol() == " " {
                    buf[(x, target_y)]
                        .set_char('╌')
                        .set_style(Style::default().fg(Color::Yellow));
                }
            }
        }
    }
}

fn render_project_list(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let projects = app.hours_by_project();

    let rows: Vec<Row> = projects
        .iter()
        .map(|(name, hours)| {
            Row::new(vec![
                Cell::from(name.clone()).style(Style::default().fg(Color::White)),
                Cell::from(format!("{:.1}h", hours)).style(Style::default().fg(Color::Cyan)),
            ])
        })
        .collect();

    let table = Table::new(rows, [Constraint::Min(20), Constraint::Length(10)])
        .header(
            Row::new(vec!["Project", "Hours"])
                .style(Style::default().fg(Color::Yellow).bold())
                .bottom_margin(1),
        )
        .block(
            Block::default()
                .title(" Projects ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Green)),
        );

    frame.render_widget(table, area);
}

fn render_presets(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let rows: Vec<Row> = app
        .presets
        .iter()
        .enumerate()
        .map(|(i, preset)| {
            let style = if i == app.preset_selected {
                Style::default().fg(Color::Black).bg(Color::Cyan).bold()
            } else {
                Style::default().fg(Color::White)
            };
            let marker = if i == app.preset_selected { "▶ " } else { "  " };
            Row::new(vec![Cell::from(format!("{}{}", marker, preset.display()))]).style(style)
        })
        .collect();

    let table = Table::new(rows, [Constraint::Min(1)]).block(
        Block::default()
            .title(" Quick Start ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow)),
    );

    frame.render_widget(table, area);
}
