use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod presets;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Timelike};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use notify::{EventKind, RecursiveMode, Watcher};
use ratatui::prelude::*;
use ratatui::widgets::*;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Pane {
    QuickStart,
    Projects,
    Frames,
}

impl Pane {
    fn next(self) -> Self {
        match self {
            Pane::QuickStart => Pane::Projects,
            Pane::Projects => Pane::Frames,
            Pane::Frames => Pane::QuickStart,
        }
    }

    fn prev(self) -> Self {
        match self {
            Pane::QuickStart => Pane::Frames,
            Pane::Projects => Pane::QuickStart,
            Pane::Frames => Pane::Projects,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum EditField {
    Project,
    Tags,
    Start,
    Stop,
}

impl EditField {
    fn next(self) -> Self {
        match self {
            EditField::Project => EditField::Tags,
            EditField::Tags => EditField::Start,
            EditField::Start => EditField::Stop,
            EditField::Stop => EditField::Project,
        }
    }

    fn prev(self) -> Self {
        match self {
            EditField::Project => EditField::Stop,
            EditField::Tags => EditField::Project,
            EditField::Start => EditField::Tags,
            EditField::Stop => EditField::Start,
        }
    }
}

#[derive(Debug, Clone)]
struct EditDialog {
    frame_index: usize, // index into the raw watson frames JSON array
    field: EditField,
    project: String,
    tags: String,
    start: String,
    stop: String,
}

#[derive(Debug, Clone)]
struct Frame {
    start: DateTime<Local>,
    stop: DateTime<Local>,
    project: String,
    tags: Vec<String>,
    raw_index: usize, // index in the watson frames JSON array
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
        .enumerate()
        .filter_map(|(raw_index, entry)| {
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
                raw_index,
            })
        })
        .collect()
}

use presets::{GoalConfig, Preset, load_config};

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

    fn date_range(&self, offset: i32) -> (NaiveDate, NaiveDate) {
        let today = Local::now().date_naive();
        match self {
            TimeFrame::Day => {
                let day = today + chrono::Duration::days(offset as i64);
                (day, day)
            }
            TimeFrame::Week => {
                let days_since_monday = today.weekday().num_days_from_monday();
                let this_monday = today - chrono::Duration::days(days_since_monday as i64);
                let monday = this_monday + chrono::Duration::weeks(offset as i64);
                let sunday = monday + chrono::Duration::days(6);
                (monday, sunday)
            }
            TimeFrame::Month => {
                let mut year = today.year();
                let mut month = today.month() as i32 + offset;
                while month < 1 {
                    month += 12;
                    year -= 1;
                }
                while month > 12 {
                    month -= 12;
                    year += 1;
                }
                let start = NaiveDate::from_ymd_opt(year, month as u32, 1).unwrap();
                let end = if month == 12 {
                    NaiveDate::from_ymd_opt(year + 1, 1, 1).unwrap()
                } else {
                    NaiveDate::from_ymd_opt(year, month as u32 + 1, 1).unwrap()
                } - chrono::Duration::days(1);
                (start, end)
            }
        }
    }
}

struct ClickableRegions {
    timeframe_tabs: Vec<(Rect, TimeFrame)>,
    nav_prev: Rect,
    nav_next: Rect,
    preset_area: Rect,
    preset_row_height: u16,
    preset_border_top: u16,
}

impl Default for ClickableRegions {
    fn default() -> Self {
        Self {
            timeframe_tabs: Vec::new(),
            nav_prev: Rect::default(),
            nav_next: Rect::default(),
            preset_area: Rect::default(),
            preset_row_height: 1,
            preset_border_top: 0,
        }
    }
}

struct App {
    frames: Vec<Frame>,
    timeframe: TimeFrame,
    timeframe_offset: i32,
    presets: Vec<Preset>,
    preset_selected: usize,
    show_help: bool,
    goal_config: GoalConfig,
    status_message: Option<(String, Instant)>,
    click_regions: ClickableRegions,
    frames_scroll_offset: usize,
    focused_pane: Pane,
    project_selected: usize,
    frame_selected: usize,
    edit_dialog: Option<EditDialog>,
}

impl App {
    fn new() -> Self {
        let (presets, goal_config) = load_config();
        Self {
            frames: load_frames(),
            timeframe: TimeFrame::Week,
            timeframe_offset: 0,
            presets,
            preset_selected: 0,
            show_help: false,
            goal_config,
            status_message: None,
            click_regions: ClickableRegions::default(),
            frames_scroll_offset: 0,
            focused_pane: Pane::QuickStart,
            project_selected: 0,
            frame_selected: 0,
            edit_dialog: None,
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

    fn start_selected_preset(&mut self) {
        if let Some(preset) = self.presets.get(self.preset_selected) {
            let display = preset.display();
            preset.start();
            self.status_message = Some((format!("Timer started: {}", display), Instant::now()));
        }
    }

    fn stop_timer(&mut self) {
        let timer = load_current_timer();
        let _ = Command::new("watson").arg("stop").output();
        if let Some(timer) = timer {
            let display = if timer.tags.is_empty() {
                timer.project
            } else {
                format!("{} +{}", timer.project, timer.tags.join(" +"))
            };
            self.status_message = Some((format!("Timer stopped: {}", display), Instant::now()));
        } else {
            self.status_message = Some(("No timer running".to_string(), Instant::now()));
        }
    }

    fn sorted_frames_desc(&self) -> Vec<&Frame> {
        let mut sorted: Vec<&Frame> = self.frames.iter().collect();
        sorted.sort_by(|a, b| b.start.cmp(&a.start));
        sorted
    }

    fn pane_up(&mut self) {
        match self.focused_pane {
            Pane::QuickStart => self.preset_up(),
            Pane::Projects => {
                if self.project_selected > 0 {
                    self.project_selected -= 1;
                }
            }
            Pane::Frames => {
                if self.frame_selected > 0 {
                    self.frame_selected -= 1;
                }
            }
        }
    }

    fn pane_down(&mut self) {
        match self.focused_pane {
            Pane::QuickStart => self.preset_down(),
            Pane::Projects => {
                let count = self.hours_by_project().len();
                if count > 0 && self.project_selected < count - 1 {
                    self.project_selected += 1;
                }
            }
            Pane::Frames => {
                let count = self.frames.len();
                if count > 0 && self.frame_selected < count - 1 {
                    self.frame_selected += 1;
                }
            }
        }
    }

    fn pane_enter(&mut self) {
        match self.focused_pane {
            Pane::QuickStart => self.start_selected_preset(),
            Pane::Projects => {}
            Pane::Frames => self.open_edit_dialog(),
        }
    }

    fn open_edit_dialog(&mut self) {
        let sorted = self.sorted_frames_desc();
        if let Some(selected_frame) = sorted.get(self.frame_selected) {
            self.edit_dialog = Some(EditDialog {
                frame_index: selected_frame.raw_index,
                field: EditField::Project,
                project: selected_frame.project.clone(),
                tags: selected_frame.tags.join(" "),
                start: selected_frame.start.format("%Y-%m-%d %H:%M").to_string(),
                stop: selected_frame.stop.format("%Y-%m-%d %H:%M").to_string(),
            });
        }
    }

    fn save_edit_dialog(&mut self) {
        let dialog = match self.edit_dialog.take() {
            Some(dialog) => dialog,
            None => return,
        };

        let start = match chrono::NaiveDateTime::parse_from_str(&dialog.start, "%Y-%m-%d %H:%M") {
            Ok(naive) => match Local.from_local_datetime(&naive).single() {
                Some(local_dt) => local_dt,
                None => {
                    self.status_message = Some(("Invalid start time".to_string(), Instant::now()));
                    return;
                }
            },
            Err(_) => {
                self.status_message = Some(("Invalid start format (use YYYY-MM-DD HH:MM)".to_string(), Instant::now()));
                return;
            }
        };

        let stop = match chrono::NaiveDateTime::parse_from_str(&dialog.stop, "%Y-%m-%d %H:%M") {
            Ok(naive) => match Local.from_local_datetime(&naive).single() {
                Some(local_dt) => local_dt,
                None => {
                    self.status_message = Some(("Invalid stop time".to_string(), Instant::now()));
                    return;
                }
            },
            Err(_) => {
                self.status_message = Some(("Invalid stop format (use YYYY-MM-DD HH:MM)".to_string(), Instant::now()));
                return;
            }
        };

        let path = watson_frames_path();
        let data = fs::read_to_string(&path).unwrap_or_else(|_| "[]".to_string());
        let mut raw: Vec<serde_json::Value> = serde_json::from_str(&data).unwrap_or_default();

        if let Some(entry) = raw.get_mut(dialog.frame_index) {
            if let Some(arr) = entry.as_array_mut() {
                let start_ts = start.timestamp();
                let stop_ts = stop.timestamp();
                let now_ts = Local::now().timestamp();
                let tags: Vec<serde_json::Value> = dialog
                    .tags
                    .split_whitespace()
                    .map(|tag| serde_json::Value::String(tag.trim_start_matches('+').to_string()))
                    .collect();

                if arr.len() >= 6 {
                    arr[0] = serde_json::json!(start_ts);
                    arr[1] = serde_json::json!(stop_ts);
                    arr[2] = serde_json::json!(dialog.project);
                    arr[4] = serde_json::Value::Array(tags);
                    arr[5] = serde_json::json!(now_ts);
                }

                if let Ok(json_str) = serde_json::to_string(&raw) {
                    let _ = fs::write(&path, json_str);
                    self.status_message = Some(("Frame updated".to_string(), Instant::now()));
                    self.reload();
                    return;
                }
            }
        }

        self.status_message = Some(("Failed to update frame".to_string(), Instant::now()));
    }

    fn active_status(&self) -> Option<&str> {
        if let Some((ref message, ref timestamp)) = self.status_message {
            if timestamp.elapsed() < Duration::from_secs(3) {
                return Some(message);
            }
        }
        None
    }

    fn filtered_frames(&self) -> Vec<&Frame> {
        let (start, end) = self.timeframe.date_range(self.timeframe_offset);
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
        let (start, end) = self.timeframe.date_range(self.timeframe_offset);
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

    fn calendar_data(&self) -> Vec<(NaiveDate, f64)> {
        let (start, end) = self.timeframe.date_range(self.timeframe_offset);
        let now = Local::now();
        let current_timer = load_current_timer();

        let mut result = Vec::new();
        let mut day = start;
        while day <= end {
            let mut hours: f64 = self
                .frames
                .iter()
                .filter(|f| f.start.date_naive() == day)
                .map(|f| f.duration_hours())
                .sum();
            if let Some(ref timer) = current_timer {
                if timer.start.date_naive() == day {
                    hours += (now - timer.start).num_seconds() as f64 / 3600.0;
                }
            }
            result.push((day, hours));
            day += chrono::Duration::days(1);
        }
        result
    }

    fn today_hours(&self) -> f64 {
        let today = Local::now().date_naive();
        self.frames
            .iter()
            .filter(|f| f.start.date_naive() == today)
            .map(|f| f.duration_hours())
            .sum()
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
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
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

        terminal.draw(|frame| ui(frame, &mut app))?;

        if event::poll(Duration::from_millis(250))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if app.edit_dialog.is_some() {
                        match key.code {
                            KeyCode::Esc => {
                                app.edit_dialog = None;
                            }
                            KeyCode::Enter => {
                                app.save_edit_dialog();
                            }
                            KeyCode::Tab => {
                                if let Some(ref mut dialog) = app.edit_dialog {
                                    dialog.field = dialog.field.next();
                                }
                            }
                            KeyCode::BackTab => {
                                if let Some(ref mut dialog) = app.edit_dialog {
                                    dialog.field = dialog.field.prev();
                                }
                            }
                            KeyCode::Backspace => {
                                if let Some(ref mut dialog) = app.edit_dialog {
                                    match dialog.field {
                                        EditField::Project => { dialog.project.pop(); }
                                        EditField::Tags => { dialog.tags.pop(); }
                                        EditField::Start => { dialog.start.pop(); }
                                        EditField::Stop => { dialog.stop.pop(); }
                                    }
                                }
                            }
                            KeyCode::Char(character) => {
                                if let Some(ref mut dialog) = app.edit_dialog {
                                    match dialog.field {
                                        EditField::Project => dialog.project.push(character),
                                        EditField::Tags => dialog.tags.push(character),
                                        EditField::Start => dialog.start.push(character),
                                        EditField::Stop => dialog.stop.push(character),
                                    }
                                }
                            }
                            _ => {}
                        }
                    } else if app.show_help {
                        match key.code {
                            KeyCode::Char('?') | KeyCode::Esc | KeyCode::Char('q') => {
                                app.show_help = false;
                            }
                            _ => {}
                        }
                    } else {
                        match key.code {
                            KeyCode::Char('q') | KeyCode::Esc => break,
                            KeyCode::Char('?') => app.show_help = true,
                            KeyCode::Tab => {
                                app.focused_pane = app.focused_pane.next();
                            }
                            KeyCode::BackTab => {
                                app.focused_pane = app.focused_pane.prev();
                            }
                            KeyCode::Char('d') | KeyCode::Char('1') => {
                                app.timeframe = TimeFrame::Day;
                                app.timeframe_offset = 0;
                            }
                            KeyCode::Char('w') | KeyCode::Char('2') => {
                                app.timeframe = TimeFrame::Week;
                                app.timeframe_offset = 0;
                            }
                            KeyCode::Char('m') | KeyCode::Char('3') => {
                                app.timeframe = TimeFrame::Month;
                                app.timeframe_offset = 0;
                            }
                            KeyCode::Left | KeyCode::Char('h') => {
                                app.timeframe_offset -= 1;
                            }
                            KeyCode::Right | KeyCode::Char('l') => {
                                app.timeframe_offset += 1;
                            }
                            KeyCode::Char('t') => {
                                app.timeframe_offset = 0;
                            }
                            KeyCode::Up | KeyCode::Char('k') => app.pane_up(),
                            KeyCode::Down | KeyCode::Char('j') => app.pane_down(),
                            KeyCode::Enter => app.pane_enter(),
                            KeyCode::Char('s') => app.stop_timer(),
                            _ => {}
                        }
                    }
                }
                Event::Mouse(mouse) => {
                    if app.show_help {
                        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                            app.show_help = false;
                        }
                    } else {
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                let col = mouse.column;
                                let row = mouse.row;
                                // Timeframe tabs
                                for (rect, timeframe) in &app.click_regions.timeframe_tabs {
                                    if rect_contains(rect, col, row) {
                                        app.timeframe = *timeframe;
                                        app.timeframe_offset = 0;
                                        break;
                                    }
                                }
                                // Navigation arrows
                                if rect_contains(&app.click_regions.nav_prev, col, row) {
                                    app.timeframe_offset -= 1;
                                } else if rect_contains(&app.click_regions.nav_next, col, row) {
                                    app.timeframe_offset += 1;
                                }
                                // Preset list click
                                let preset_area = app.click_regions.preset_area;
                                if rect_contains(&preset_area, col, row) {
                                    let row_offset = row.saturating_sub(app.click_regions.preset_border_top);
                                    let index = (row_offset / app.click_regions.preset_row_height) as usize;
                                    if index < app.presets.len() {
                                        if app.preset_selected == index {
                                            app.start_selected_preset();
                                        } else {
                                            app.preset_selected = index;
                                        }
                                    }
                                }
                            }
                            MouseEventKind::ScrollUp => app.pane_up(),
                            MouseEventKind::ScrollDown => app.pane_down(),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    Ok(())
}

fn rect_contains(rect: &Rect, column: u16, row: u16) -> bool {
    column >= rect.x
        && column < rect.x + rect.width
        && row >= rect.y
        && row < rect.y + rect.height
}

fn ui(frame: &mut ratatui::Frame, app: &mut App) {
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

    // Daily and weekly totals including running timer
    let running_hours = timer
        .as_ref()
        .map(|t| (Local::now() - t.start).num_seconds() as f64 / 3600.0)
        .unwrap_or(0.0);
    let day_total = app.today_hours() + running_hours;
    let day_h = day_total as u32;
    let day_m = ((day_total - day_h as f64) * 60.0).round() as u32;
    let week_total = app.this_week_hours() + running_hours;
    let week_h = week_total as u32;
    let week_m = ((week_total - week_h as f64) * 60.0).round() as u32;
    let totals_spans = vec![
        Span::styled(
            format!("  Day: {:02}:{:02}", day_h, day_m),
            Style::default().fg(Color::Yellow).bold(),
        ),
        Span::styled("  │", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("  Week: {:02}:{:02} ", week_h, week_m),
            Style::default().fg(Color::Yellow).bold(),
        ),
    ];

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
        let mut timer_spans = vec![
            Span::raw(" "),
            Span::styled("● ", Style::default().fg(Color::Green)),
            Span::styled(&t.project, Style::default().fg(Color::White).bold()),
            Span::styled(tags_str, Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("  {:02}:{:02}:{:02}", h, m, s),
                Style::default().fg(Color::Green).bold(),
            ),
            Span::styled("  │", Style::default().fg(Color::DarkGray)),
        ];
        timer_spans.extend(totals_spans);
        let timer_line = Line::from(timer_spans);
        let timer_widget = Paragraph::new(timer_line).block(title_block);
        frame.render_widget(timer_widget, outer[0]);
    } else {
        let mut idle_spans = vec![
            Span::raw(" "),
            Span::styled("○ ", Style::default().fg(Color::DarkGray)),
            Span::styled("No timer running", Style::default().fg(Color::DarkGray)),
            Span::styled("  │", Style::default().fg(Color::DarkGray)),
        ];
        idle_spans.extend(totals_spans);
        let idle_line = Line::from(idle_spans);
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
        .constraints([Constraint::Length(8), Constraint::Min(0)])
        .split(main_layout[0]);

    // Stats box
    render_stats(frame, left_layout[0], app);

    // Chart / Calendar
    if app.timeframe == TimeFrame::Month {
        render_calendar(frame, left_layout[1], app);
    } else {
        render_daily_chart(frame, left_layout[1], app);
    }

    // Right panel: quick start (compact) + projects + frames
    let preset_height = (app.presets.len() as u16 + 2).max(3); // rows + border
    let right_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(preset_height),
            Constraint::Percentage(40),
            Constraint::Percentage(60),
        ])
        .split(main_layout[1]);

    render_presets(frame, right_layout[0], app);
    render_project_list(frame, right_layout[1], app);
    render_frames_list(frame, right_layout[2], app);

    // Footer
    let footer_widget = if let Some(status) = app.active_status() {
        Paragraph::new(Line::from(vec![
            Span::styled(" ✓ ", Style::default().fg(Color::Green).bold()),
            Span::styled(status, Style::default().fg(Color::White).bold()),
        ]))
    } else {
        Paragraph::new(" [←/→] Navigate  [d] Day  [w] Week  [m] Month  [t] Today  [↑/↓] Select  [Enter/Click] Start  [s] Stop  [?] Help  [q] Quit")
            .style(Style::default().fg(Color::DarkGray))
    };
    frame.render_widget(footer_widget, outer[3]);

    // Help overlay
    if app.show_help {
        render_help(frame, area);
    }

    // Edit dialog overlay
    if let Some(ref dialog) = app.edit_dialog {
        render_edit_dialog(frame, area, dialog);
    }
}

fn render_help(frame: &mut ratatui::Frame, area: Rect) {
    let help_width = 54_u16;
    let help_height = 26_u16;
    let popup_x = area.x + area.width.saturating_sub(help_width) / 2;
    let popup_y = area.y + area.height.saturating_sub(help_height) / 2;
    let popup_area = Rect::new(popup_x, popup_y, help_width.min(area.width), help_height.min(area.height));

    frame.render_widget(Clear, popup_area);

    let key_style = Style::default().fg(Color::Cyan).bold();
    let desc_style = Style::default().fg(Color::White);
    let section_style = Style::default().fg(Color::Yellow).bold();

    let lines = vec![
        Line::from(""),
        Line::from(Span::styled("  Navigation", section_style)),
        Line::from(vec![Span::styled("    ←  h  ", key_style), Span::styled("Previous period", desc_style)]),
        Line::from(vec![Span::styled("    →  l  ", key_style), Span::styled("Next period", desc_style)]),
        Line::from(vec![Span::styled("    t     ", key_style), Span::styled("Jump to today", desc_style)]),
        Line::from(""),
        Line::from(Span::styled("  Time Frame", section_style)),
        Line::from(vec![Span::styled("    d  1  ", key_style), Span::styled("Day view", desc_style)]),
        Line::from(vec![Span::styled("    w  2  ", key_style), Span::styled("Week view", desc_style)]),
        Line::from(vec![Span::styled("    m  3  ", key_style), Span::styled("Month view", desc_style)]),
        Line::from(""),
        Line::from(Span::styled("  Panes", section_style)),
        Line::from(vec![Span::styled("    Tab   ", key_style), Span::styled("Next pane", desc_style)]),
        Line::from(vec![Span::styled("    S-Tab ", key_style), Span::styled("Previous pane", desc_style)]),
        Line::from(vec![Span::styled("    ↑  k  ", key_style), Span::styled("Select previous item", desc_style)]),
        Line::from(vec![Span::styled("    ↓  j  ", key_style), Span::styled("Select next item", desc_style)]),
        Line::from(vec![Span::styled("    Enter ", key_style), Span::styled("Start preset / Edit frame", desc_style)]),
        Line::from(vec![Span::styled("    s     ", key_style), Span::styled("Stop current timer", desc_style)]),
        Line::from(""),
        Line::from(Span::styled("  General", section_style)),
        Line::from(vec![Span::styled("    ?     ", key_style), Span::styled("Toggle this help", desc_style)]),
        Line::from(vec![Span::styled("    q Esc ", key_style), Span::styled("Quit / Close help", desc_style)]),
    ];

    let block = Block::default()
        .title(" Help ")
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, popup_area);
}

fn render_timeframe_selector(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let options = [TimeFrame::Day, TimeFrame::Week, TimeFrame::Month];

    // Track horizontal cursor to record click regions for each tab
    let mut cursor_x = area.x + 1; // leading space
    app.click_regions.timeframe_tabs.clear();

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
            let key_text = format!(" [{}] ", k);
            let label_text = format!("{} ", tf.label());
            let tab_width = key_text.len() as u16 + label_text.len() as u16;
            app.click_regions
                .timeframe_tabs
                .push((Rect::new(cursor_x, area.y, tab_width, 1), *tf));
            cursor_x += tab_width + 1; // +1 for separator space
            vec![
                Span::styled(key_text, key),
                Span::styled(label_text, style),
                Span::raw(" "),
            ]
        })
        .collect();

    let (start, end) = app.timeframe.date_range(app.timeframe_offset);
    let range_label = if start == end {
        start.format("%d.%m.%Y").to_string()
    } else {
        format!("{} – {}", start.format("%d.%m.%Y"), end.format("%d.%m.%Y"))
    };

    let nav_prev_text = "  │  ◀ ";
    let nav_prev_x = cursor_x;
    let nav_prev_width = nav_prev_text.chars().count() as u16;
    // The clickable ◀ is at the end of this span
    app.click_regions.nav_prev = Rect::new(nav_prev_x, area.y, nav_prev_width, 1);

    let nav_next_text = " ▶";
    let range_label_width = range_label.chars().count() as u16;
    let nav_next_x = nav_prev_x + nav_prev_width + range_label_width;
    let nav_next_width = nav_next_text.chars().count() as u16;
    app.click_regions.nav_next = Rect::new(nav_next_x, area.y, nav_next_width, 1);

    let mut all_spans = vec![Span::raw(" ")];
    all_spans.extend(spans);
    all_spans.push(Span::styled(
        nav_prev_text,
        Style::default().fg(Color::DarkGray),
    ));
    all_spans.push(Span::styled(
        range_label,
        if app.timeframe_offset == 0 {
            Style::default().fg(Color::DarkGray)
        } else {
            Style::default().fg(Color::Yellow)
        },
    ));
    all_spans.push(Span::styled(
        nav_next_text,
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
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Calculate progress bar data based on selected period
    let (range_start, range_end) = app.timeframe.date_range(app.timeframe_offset);
    let today = Local::now().date_naive();
    let period_includes_today = today >= range_start && today <= range_end;
    let running_hours = if period_includes_today {
        load_current_timer()
            .map(|t| (Local::now() - t.start).num_seconds() as f64 / 3600.0)
            .unwrap_or(0.0)
    } else {
        0.0
    };

    let filtered_hours = app.filtered_hours() + running_hours;

    let (goal_label, current_hours, goal_hours) = match app.timeframe {
        TimeFrame::Day => ("Day goal:", filtered_hours, app.goal_config.daily_goal_hours),
        TimeFrame::Week => ("Week goal:", filtered_hours, app.goal_config.weekly_goal_hours),
        TimeFrame::Month => ("Month goal:", filtered_hours, app.goal_config.weekly_goal_hours * 4.0),
    };

    let percentage = if goal_hours > 0.0 {
        current_hours / goal_hours * 100.0
    } else {
        0.0
    };

    let progress_color = if percentage >= 100.0 {
        Color::Green
    } else if percentage >= 60.0 {
        Color::Yellow
    } else {
        Color::Red
    };

    let current_h = current_hours as u32;
    let current_m = ((current_hours - current_h as f64) * 60.0).round() as u32;
    let goal_h = goal_hours as u32;
    let goal_m = ((goal_hours - goal_h as f64) * 60.0).round() as u32;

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

    // Split inner area: text lines on top, progress bar at bottom
    let stats_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);

    let paragraph = Paragraph::new(text).wrap(Wrap { trim: true });
    frame.render_widget(paragraph, stats_layout[0]);

    // Progress bar line
    let bar_area = stats_layout[1];
    let label_text = format!("{:<16}", goal_label);
    let label_width = label_text.len() as u16;
    let progress_text = format!(" {:02}:{:02} / {:02}:{:02}  {:>3.0}%", current_h, current_m, goal_h, goal_m, percentage);
    let progress_text_width = progress_text.len() as u16;
    let bar_width = bar_area.width.saturating_sub(label_width + progress_text_width);

    let filled = ((bar_width as f64 * percentage / 100.0).round() as u16).min(bar_width);

    let mut bar_spans = vec![
        Span::styled(label_text, Style::default().fg(Color::Gray)),
    ];

    // For week view, add hairlines at each daily goal boundary
    if matches!(app.timeframe, TimeFrame::Week) && goal_hours > 0.0 {
        let daily_goal = app.goal_config.daily_goal_hours;
        let num_days = 5u16;
        let mut hairline_positions: Vec<u16> = (1..num_days)
            .map(|day| ((day as f64 * daily_goal / goal_hours) * bar_width as f64).round() as u16)
            .filter(|&pos| pos > 0 && pos < bar_width)
            .collect();
        hairline_positions.dedup();

        let mut col = 0u16;
        for pos in &hairline_positions {
            let segment_end = *pos;
            if col < segment_end {
                let seg_len = segment_end - col;
                let filled_in_seg = if col < filled { (filled - col).min(seg_len) } else { 0 };
                let empty_in_seg = seg_len - filled_in_seg;
                if filled_in_seg > 0 {
                    bar_spans.push(Span::styled("█".repeat(filled_in_seg as usize), Style::default().fg(progress_color)));
                }
                if empty_in_seg > 0 {
                    bar_spans.push(Span::styled("░".repeat(empty_in_seg as usize), Style::default().fg(Color::DarkGray)));
                }
            }
            // Hairline: use thin pipe character
            if col < bar_width {
                let hairline_style = if *pos <= filled {
                    Style::default().fg(Color::Black)
                } else {
                    Style::default().fg(Color::Gray)
                };
                bar_spans.push(Span::styled("│", hairline_style));
            }
            col = segment_end + 1;
        }
        // Remaining segment after last hairline
        if col < bar_width {
            let remaining = bar_width - col;
            let filled_in_seg = if col < filled { (filled - col).min(remaining) } else { 0 };
            let empty_in_seg = remaining - filled_in_seg;
            if filled_in_seg > 0 {
                bar_spans.push(Span::styled("█".repeat(filled_in_seg as usize), Style::default().fg(progress_color)));
            }
            if empty_in_seg > 0 {
                bar_spans.push(Span::styled("░".repeat(empty_in_seg as usize), Style::default().fg(Color::DarkGray)));
            }
        }
    } else {
        let empty = bar_width.saturating_sub(filled);
        bar_spans.push(Span::styled("█".repeat(filled as usize), Style::default().fg(progress_color)));
        bar_spans.push(Span::styled("░".repeat(empty as usize), Style::default().fg(Color::DarkGray)));
    }

    bar_spans.push(Span::styled(progress_text, Style::default().fg(progress_color).bold()));

    let bar_line = Paragraph::new(Line::from(bar_spans));
    frame.render_widget(bar_line, bar_area);
}

fn render_daily_chart(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let data = app.chart_data();

    let (range_start, range_end) = app.timeframe.date_range(app.timeframe_offset);
    let chart_title = if app.timeframe_offset == 0 {
        match app.timeframe {
            TimeFrame::Day => " Today ".to_string(),
            TimeFrame::Week => " This Week ".to_string(),
            TimeFrame::Month => " This Month ".to_string(),
        }
    } else {
        match app.timeframe {
            TimeFrame::Day => format!(" {} ", range_start.format("%a %d %b %Y")),
            TimeFrame::Week => format!(
                " {} – {} ",
                range_start.format("%d %b"),
                range_end.format("%d %b %Y")
            ),
            TimeFrame::Month => format!(" {} ", range_start.format("%B %Y")),
        }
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

fn heatmap_color(hours: f64) -> Color {
    if hours <= 0.0 {
        Color::DarkGray
    } else if hours < 2.0 {
        Color::Indexed(22) // dark green
    } else if hours < 4.0 {
        Color::Indexed(28) // medium green
    } else if hours < 6.0 {
        Color::Indexed(34) // green
    } else if hours < 8.0 {
        Color::Indexed(40) // bright green
    } else {
        Color::Indexed(46) // vivid green
    }
}

fn render_calendar(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let (range_start, range_end) = app.timeframe.date_range(app.timeframe_offset);
    let chart_title = if app.timeframe_offset == 0 {
        " This Month ".to_string()
    } else {
        format!(" {} ", range_start.format("%B %Y"))
    };

    let outer_block = Block::default()
        .title(chart_title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Magenta));
    let inner = outer_block.inner(area);
    frame.render_widget(outer_block, area);

    if inner.width < 28 || inner.height < 3 {
        return;
    }

    let data = app.calendar_data();
    let hours_map: HashMap<NaiveDate, f64> = data.into_iter().collect();
    let today = Local::now().date_naive();

    // Square cells: col_width determined by available width, row_height ≈ col_width/2
    // because terminal characters are roughly twice as tall as wide
    let col_width = inner.width / 7;
    let row_height = (col_width / 2).max(3);
    let header_height: u16 = 1;

    // Use 6 weeks (the maximum a month can span) for consistent row height
    let first_day_weekday = range_start.weekday().num_days_from_monday();
    let grid_start = range_start - chrono::Duration::days(first_day_weekday as i64);
    let max_weeks: u16 = 6;
    let legend_height: u16 = 1;
    let needed_height = header_height + max_weeks * row_height + legend_height;

    // If space is tight, shrink row_height but keep minimum of 3
    let row_height = if needed_height > inner.height && inner.height > header_height + legend_height {
        ((inner.height - header_height - legend_height) / max_weeks).max(3)
    } else {
        row_height
    };

    // Day-of-week header
    let day_names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let header_cells: Vec<Cell> = day_names
        .iter()
        .map(|name| {
            Cell::from(Span::styled(
                format!("{:^width$}", name, width = col_width as usize),
                Style::default().fg(Color::Yellow).bold(),
            ))
        })
        .collect();
    let header_row = Row::new(header_cells).height(header_height);

    // Build week rows
    let mut rows: Vec<Row> = Vec::new();
    let mut current = grid_start;
    let col_w = col_width as usize;

    loop {
        let mut cells: Vec<Cell> = Vec::new();
        for _col in 0..7 {
            let in_month = current >= range_start && current <= range_end;
            let hours = hours_map.get(&current).copied().unwrap_or(0.0);

            let has_hours = in_month && hours > 0.0;
            let bg_color = if has_hours {
                heatmap_color(hours)
            } else {
                Color::Reset
            };

            // Build multi-line cell content: pad top, day number, hours, pad bottom
            let mut lines: Vec<Line> = Vec::new();
            let content_lines: u16 = if has_hours { 2 } else { 1 };
            let top_pad = (row_height.saturating_sub(content_lines)) / 2;
            let bottom_pad = row_height.saturating_sub(content_lines).saturating_sub(top_pad);

            let blank_line = Line::from(Span::styled(
                format!("{:width$}", "", width = col_w),
                Style::default().bg(bg_color),
            ));

            for _ in 0..top_pad {
                lines.push(blank_line.clone());
            }

            if !in_month {
                lines.push(Line::from(Span::styled(
                    format!("{:width$}", "", width = col_w),
                    Style::default(),
                )));
            } else if has_hours {
                let day_style = if current == today {
                    Style::default().fg(Color::Black).bg(bg_color).bold().underlined()
                } else {
                    Style::default().fg(Color::Black).bg(bg_color).bold()
                };
                lines.push(Line::from(Span::styled(
                    format!("{:^width$}", current.day(), width = col_w),
                    day_style,
                )));
                lines.push(Line::from(Span::styled(
                    format!("{:^width$}", format!("{:.1}h", hours), width = col_w),
                    Style::default().fg(Color::Black).bg(bg_color),
                )));
            } else {
                let day_style = if current == today {
                    Style::default().fg(Color::White).bold().underlined()
                } else {
                    Style::default().fg(Color::DarkGray)
                };
                lines.push(Line::from(Span::styled(
                    format!("{:^width$}", current.day(), width = col_w),
                    day_style,
                )));
            }

            for _ in 0..bottom_pad {
                lines.push(blank_line.clone());
            }

            cells.push(Cell::from(Text::from(lines)));
            current += chrono::Duration::days(1);
        }
        rows.push(Row::new(cells).height(row_height));

        if current > range_end {
            break;
        }
    }

    let actual_weeks = rows.len() as u16;
    let table_height = header_height + actual_weeks * row_height;

    let widths: Vec<Constraint> = (0..7).map(|_| Constraint::Length(col_width)).collect();

    let table = Table::new(rows, &widths)
        .header(header_row)
        .column_spacing(0);

    let table_area = Rect::new(inner.x, inner.y, inner.width, inner.height.min(table_height));
    frame.render_widget(table, table_area);

    // Legend below the table
    let legend_y = inner.y + table_height;
    if legend_y < inner.y + inner.height {
        let legend_labels = [
            ("0h", Color::DarkGray),
            ("2h", Color::Indexed(22)),
            ("4h", Color::Indexed(28)),
            ("6h", Color::Indexed(34)),
            ("8h", Color::Indexed(40)),
            ("8h+", Color::Indexed(46)),
        ];
        let mut legend_spans: Vec<Span> = vec![Span::styled(" ", Style::default())];
        for (label, color) in &legend_labels {
            legend_spans.push(Span::styled("██", Style::default().fg(*color)));
            legend_spans.push(Span::styled(
                format!(" {} ", label),
                Style::default().fg(Color::DarkGray),
            ));
        }
        let legend = Paragraph::new(Line::from(legend_spans));
        let legend_area = Rect::new(inner.x, legend_y, inner.width, 1);
        frame.render_widget(legend, legend_area);
    }
}

fn render_project_list(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let projects = app.hours_by_project();
    let focused = app.focused_pane == Pane::Projects;

    let rows: Vec<Row> = projects
        .iter()
        .enumerate()
        .map(|(index, (name, hours))| {
            let style = if focused && index == app.project_selected {
                Style::default().fg(Color::Black).bg(Color::Green).bold()
            } else {
                Style::default()
            };
            Row::new(vec![
                Cell::from(name.clone()).style(if focused && index == app.project_selected {
                    style
                } else {
                    Style::default().fg(Color::White)
                }),
                Cell::from(format!("{:.1}h", hours)).style(if focused && index == app.project_selected {
                    style
                } else {
                    Style::default().fg(Color::Cyan)
                }),
            ])
        })
        .collect();

    let border_color = if focused { Color::Green } else { Color::DarkGray };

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
                .border_style(Style::default().fg(border_color)),
        );

    frame.render_widget(table, area);
}

fn render_presets(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    // Record preset click region: inner area (excluding border)
    // Border is 1 cell on each side
    let inner_area = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(2));
    app.click_regions.preset_area = inner_area;
    app.click_regions.preset_border_top = inner_area.y;
    app.click_regions.preset_row_height = 1;

    let focused = app.focused_pane == Pane::QuickStart;

    let rows: Vec<Row> = app
        .presets
        .iter()
        .enumerate()
        .map(|(i, preset)| {
            let is_selected = focused && i == app.preset_selected;
            let style = if is_selected {
                Style::default().fg(Color::Black).bg(Color::Cyan).bold()
            } else {
                Style::default().fg(Color::White)
            };
            let marker = if is_selected { "▶ " } else { "  " };
            Row::new(vec![Cell::from(format!("{}{}", marker, preset.display()))]).style(style)
        })
        .collect();

    let border_color = if app.focused_pane == Pane::QuickStart {
        Color::Yellow
    } else {
        Color::DarkGray
    };

    let table = Table::new(rows, [Constraint::Min(1)]).block(
        Block::default()
            .title(" Quick Start ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color)),
    );

    frame.render_widget(table, area);
}

fn render_frames_list(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let focused = app.focused_pane == Pane::Frames;
    let border_color = if focused { Color::Blue } else { Color::DarkGray };

    let block = Block::default()
        .title(" Frames ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 {
        return;
    }

    let current_timer = load_current_timer();
    let visible_rows = inner.height as usize;

    // Build entries: current timer first (if running), then completed frames newest-first
    let mut lines: Vec<Line> = Vec::new();

    if let Some(ref timer) = current_timer {
        let elapsed = Local::now() - timer.start;
        let hours = elapsed.num_hours();
        let minutes = elapsed.num_minutes() % 60;
        let tags_str = if timer.tags.is_empty() {
            String::new()
        } else {
            format!(" +{}", timer.tags.join(" +"))
        };
        lines.push(Line::from(vec![
            Span::styled("● ", Style::default().fg(Color::Green)),
            Span::styled(
                format!("{} ", timer.start.format("%d.%m")),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(
                timer.start.format("%H:%M").to_string(),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(" – now  ", Style::default().fg(Color::DarkGray)),
            Span::styled(&timer.project, Style::default().fg(Color::White).bold()),
            Span::styled(tags_str, Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("  {:02}:{:02}", hours, minutes),
                Style::default().fg(Color::Green).bold(),
            ),
        ]));
    }

    // Completed frames, newest first
    let sorted_frames = app.sorted_frames_desc();

    let skip = app.frames_scroll_offset;
    for (display_index, completed_frame) in sorted_frames.iter().skip(skip).enumerate() {
        if lines.len() >= visible_rows {
            break;
        }
        let duration = completed_frame.duration_hours();
        let duration_h = duration as u32;
        let duration_m = ((duration - duration_h as f64) * 60.0).round() as u32;
        let tags_str = if completed_frame.tags.is_empty() {
            String::new()
        } else {
            format!(" +{}", completed_frame.tags.join(" +"))
        };

        let frame_date = completed_frame.start.date_naive();
        let date_prefix = format!("{} ", frame_date.format("%d.%m"));

        let is_selected = focused && display_index == app.frame_selected;

        if is_selected {
            let selected_style = Style::default().fg(Color::Black).bg(Color::Blue).bold();
            lines.push(Line::from(vec![
                Span::styled(
                    format!(
                        "▶ {}{}–{} {}{}  {:02}:{:02}",
                        date_prefix,
                        completed_frame.start.format("%H:%M"),
                        completed_frame.stop.format("%H:%M"),
                        completed_frame.project,
                        tags_str,
                        duration_h,
                        duration_m,
                    ),
                    selected_style,
                ),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::styled("  ", Style::default()),
                Span::styled(
                    format!(
                        "{}{}–{}",
                        date_prefix,
                        completed_frame.start.format("%H:%M"),
                        completed_frame.stop.format("%H:%M"),
                    ),
                    Style::default().fg(Color::DarkGray),
                ),
                Span::styled(
                    format!(" {}", completed_frame.project),
                    Style::default().fg(Color::White),
                ),
                Span::styled(tags_str, Style::default().fg(Color::DarkGray)),
                Span::styled(
                    format!("  {:02}:{:02}", duration_h, duration_m),
                    Style::default().fg(Color::Cyan),
                ),
            ]));
        }
    }

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}

fn render_edit_dialog(frame: &mut ratatui::Frame, area: Rect, dialog: &EditDialog) {
    let dialog_width = 50_u16;
    let dialog_height = 12_u16;
    let popup_x = area.x + area.width.saturating_sub(dialog_width) / 2;
    let popup_y = area.y + area.height.saturating_sub(dialog_height) / 2;
    let popup_area = Rect::new(
        popup_x,
        popup_y,
        dialog_width.min(area.width),
        dialog_height.min(area.height),
    );

    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" Edit Frame ")
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let label_style = Style::default().fg(Color::Gray);
    let value_style = Style::default().fg(Color::White);
    let active_style = Style::default().fg(Color::Yellow).bold();

    let field_line = |label: &str, value: &str, field: EditField| -> Line {
        let is_active = dialog.field == field;
        let display_value = if is_active {
            format!("{}▏", value)
        } else {
            value.to_string()
        };
        Line::from(vec![
            Span::styled(format!("  {:<10}", label), label_style),
            Span::styled(
                display_value,
                if is_active { active_style } else { value_style },
            ),
        ])
    };

    let lines = vec![
        Line::from(""),
        field_line("Project:", &dialog.project, EditField::Project),
        Line::from(""),
        field_line("Tags:", &dialog.tags, EditField::Tags),
        Line::from(""),
        field_line("Start:", &dialog.start, EditField::Start),
        Line::from(""),
        field_line("Stop:", &dialog.stop, EditField::Stop),
        Line::from(""),
        Line::from(Span::styled(
            "  Tab: next field  Enter: save  Esc: cancel",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, popup_area);
}
