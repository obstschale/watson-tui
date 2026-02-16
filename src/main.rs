use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, TimeZone};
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

fn watson_frames_path() -> PathBuf {
    if cfg!(target_os = "macos") {
        dirs::home_dir()
            .unwrap()
            .join("Library/Application Support/watson/frames")
    } else {
        dirs::config_dir().unwrap().join("watson/frames")
    }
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

struct App {
    frames: Vec<Frame>,
}

impl App {
    fn new() -> Self {
        Self {
            frames: load_frames(),
        }
    }

    fn reload(&mut self) {
        self.frames = load_frames();
    }

    fn total_hours(&self) -> f64 {
        self.frames.iter().map(|f| f.duration_hours()).sum()
    }

    fn hours_by_project(&self) -> Vec<(String, f64)> {
        let mut map: HashMap<String, f64> = HashMap::new();
        for f in &self.frames {
            *map.entry(f.project.clone()).or_default() += f.duration_hours();
        }
        let mut sorted: Vec<_> = map.into_iter().collect();
        sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        sorted
    }

    fn hours_last_7_days(&self) -> Vec<(String, f64)> {
        let now = Local::now();
        let mut days = Vec::new();
        for i in (0..7).rev() {
            let day = now - chrono::Duration::days(i);
            let label = day.format("%a %d.%m").to_string();
            let hours: f64 = self
                .frames
                .iter()
                .filter(|f| f.start.date_naive() == day.date_naive())
                .map(|f| f.duration_hours())
                .sum();
            days.push((label, hours));
        }
        days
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
                if key.kind == KeyEventKind::Press
                    && matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
                {
                    break;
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
        .constraints([Constraint::Length(3), Constraint::Min(0), Constraint::Length(1)])
        .split(area);

    // Title bar
    let title = Block::default()
        .title(" 🕐 Watson TUI ")
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    frame.render_widget(title, outer[0]);

    // Main content: left (stats + bar chart) | right (project list)
    let main_layout = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
        .split(outer[1]);

    let left_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(7), Constraint::Min(0)])
        .split(main_layout[0]);

    // Stats box
    render_stats(frame, left_layout[0], app);

    // Bar chart: last 7 days
    render_daily_chart(frame, left_layout[1], app);

    // Project list
    render_project_list(frame, main_layout[1], app);

    // Footer
    let footer = Paragraph::new(" Press 'q' or Esc to quit")
        .style(Style::default().fg(Color::DarkGray));
    frame.render_widget(footer, outer[2]);
}

fn render_stats(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let block = Block::default()
        .title(" Übersicht ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let text = vec![
        Line::from(vec![
            Span::styled("Frames gesamt:  ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{}", app.frames.len()),
                Style::default().fg(Color::White).bold(),
            ),
        ]),
        Line::from(vec![
            Span::styled("Stunden gesamt: ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{:.1}h", app.total_hours()),
                Style::default().fg(Color::White).bold(),
            ),
        ]),
        Line::from(vec![
            Span::styled("Diese Woche:    ", Style::default().fg(Color::Gray)),
            Span::styled(
                format!("{:.1}h", app.this_week_hours()),
                Style::default().fg(Color::Green).bold(),
            ),
        ]),
        Line::from(vec![
            Span::styled("Dieser Monat:   ", Style::default().fg(Color::Gray)),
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
    let days = app.hours_last_7_days();

    let bar_data: Vec<Bar> = days
        .iter()
        .map(|(label, hours)| {
            Bar::default()
                .label(Line::from(label.clone()))
                .value((*hours * 10.0) as u64)
                .text_value(format!("{:.1}h", hours))
                .style(Style::default().fg(Color::Cyan))
        })
        .collect();

    let bar_chart = BarChart::default()
        .block(
            Block::default()
                .title(" Letzte 7 Tage ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Magenta)),
        )
        .data(BarGroup::default().bars(&bar_data))
        .bar_width(9)
        .bar_gap(1)
        .value_style(Style::default().fg(Color::White).bold())
        .label_style(Style::default().fg(Color::Gray));

    frame.render_widget(bar_chart, area);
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
            Row::new(vec!["Projekt", "Stunden"])
                .style(Style::default().fg(Color::Yellow).bold())
                .bottom_margin(1),
        )
        .block(
            Block::default()
                .title(" Projekte ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Green)),
        );

    frame.render_widget(table, area);
}
