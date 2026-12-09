//! The TUI: the roll-call on one screen. Three views —
//! Members, Drift, Skills — over the same library operations
//! the server and CLI expose. `v` runs a live card_verify on
//! the selected member through the same call the MCP tool
//! makes; the verdict lands in the detail pane. Skill rows
//! carry their trim state.

use std::io::Stdout;
use std::time::Duration;

use crossterm::ExecutableCommand;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use serde_json::Value;

use crate::Config;
use crate::fleet;
use crate::ops;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Members,
    Drift,
    Skills,
}

struct App {
    cfg: Config,
    tab: Tab,
    members: Vec<Value>,
    drift: Vec<Value>,
    skill_rows: Vec<Value>,
    selected: usize,
    detail: String,
    status: String,
}

impl App {
    fn refresh(&mut self) {
        if let Ok(census) = ops::fleet_census(&self.cfg) {
            self.members = census
                .get("members")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
        }
        if let Ok(report) = ops::drift_report(&self.cfg, &Value::Object(Default::default())) {
            self.drift = report
                .get("entries")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
        }
        if let Ok(census) = ops::skill_census(&self.cfg) {
            self.skill_rows = census
                .get("skills")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
        }
        self.status = format!(
            "roll called: {} members, {} drift entries, {} skills",
            self.members.len(),
            self.drift.len(),
            self.skill_rows.len()
        );
    }

    fn current_len(&self) -> usize {
        match self.tab {
            Tab::Members => self.members.len(),
            Tab::Drift => self.drift.len(),
            Tab::Skills => self.skill_rows.len(),
        }
    }

    fn verify_selected(&mut self) {
        if self.tab != Tab::Members {
            self.status = "verify applies to the Members view".to_string();
            return;
        }
        let Some(member) = self.members.get(self.selected) else {
            return;
        };
        let name = member
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.status = format!("verifying {name} live…");
        match ops::card_verify(&self.cfg, &serde_json::json!({"member": name})) {
            Ok(report) => {
                self.detail =
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string());
                self.status = format!(
                    "{name}: {}",
                    report
                        .get("verdict")
                        .and_then(Value::as_str)
                        .unwrap_or("reported")
                );
            }
            Err(e) => {
                self.detail = format!("{}: {}", e.code, e.message);
                self.status = format!("{name}: verify failed");
            }
        }
    }
}

fn member_line(m: &Value) -> String {
    let name = m.get("name").and_then(Value::as_str).unwrap_or("?");
    let install = m
        .get("install_state")
        .and_then(Value::as_str)
        .unwrap_or("?");
    let card = m
        .get("card")
        .and_then(|c| c.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("?");
    format!("{name:<14} {install:<10} card: {card}")
}

fn drift_line(d: &Value) -> String {
    let kind = d.get("kind").and_then(Value::as_str).unwrap_or("?");
    let member = d.get("member").and_then(Value::as_str).unwrap_or("?");
    let detail = d.get("detail").and_then(Value::as_str).unwrap_or("");
    format!("[{kind}] {member}: {detail}")
}

fn skill_line(s: &Value) -> String {
    let name = s.get("name").and_then(Value::as_str).unwrap_or("?");
    let ok = s.get("format_ok").and_then(Value::as_bool).unwrap_or(false);
    let home = s.get("home").and_then(Value::as_str).unwrap_or("?");
    let trim = s
        .get("trim_state")
        .and_then(Value::as_str)
        .unwrap_or("never-trimmed");
    format!(
        "{name:<40} {} ({home}) trim: {trim}",
        if ok { "ok" } else { "MALFORMED" }
    )
}

pub fn run(cfg: Config) -> std::io::Result<()> {
    let mut app = App {
        cfg,
        tab: Tab::Members,
        members: Vec::new(),
        drift: Vec::new(),
        skill_rows: Vec::new(),
        selected: 0,
        detail: "Select a member and press v to verify it live.".to_string(),
        status: String::new(),
    };
    app.refresh();

    enable_raw_mode()?;
    let mut stdout: Stdout = std::io::stdout();
    stdout.execute(EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = event_loop(&mut terminal, &mut app);

    disable_raw_mode()?;
    terminal.backend_mut().execute(LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
) -> std::io::Result<()> {
    loop {
        terminal.draw(|frame| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(8),
                    Constraint::Length(8),
                    Constraint::Length(1),
                ])
                .split(frame.area());
            let title = Paragraph::new("bespoke — the NTRanch roll-call  [Tab] view  [↑↓] move  [v] verify live  [r] refresh  [q] quit")
                .block(Block::default().borders(Borders::ALL).title("bespoke"));
            frame.render_widget(title, chunks[0]);

            let (items, heading): (Vec<ListItem>, &str) = match app.tab {
                Tab::Members => (
                    app.members.iter().map(|m| ListItem::new(member_line(m))).collect(),
                    "Members",
                ),
                Tab::Drift => (
                    app.drift.iter().map(|d| ListItem::new(drift_line(d))).collect(),
                    "Drift",
                ),
                Tab::Skills => (
                    app.skill_rows.iter().map(|s| ListItem::new(skill_line(s))).collect(),
                    "Skills",
                ),
            };
            let mut state = ListState::default();
            if app.current_len() > 0 {
                state.select(Some(app.selected.min(app.current_len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(heading))
                .highlight_style(Style::default().add_modifier(Modifier::REVERSED));
            frame.render_stateful_widget(list, chunks[1], &mut state);

            let detail = Paragraph::new(app.detail.clone())
                .block(Block::default().borders(Borders::ALL).title("Detail"))
                .wrap(Wrap { trim: false });
            frame.render_widget(detail, chunks[2]);
            frame.render_widget(Paragraph::new(Span::raw(app.status.clone())), chunks[3]);
        })?;

        if event::poll(Duration::from_millis(250))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Tab => {
                    app.tab = match app.tab {
                        Tab::Members => Tab::Drift,
                        Tab::Drift => Tab::Skills,
                        Tab::Skills => Tab::Members,
                    };
                    app.selected = 0;
                    app.detail = match app.tab {
                        Tab::Members => fleet::discover(&app.cfg)
                            .members
                            .get(app.selected)
                            .map(|m| format!("{} — {}", m.name, m.card.state))
                            .unwrap_or_default(),
                        _ => String::new(),
                    };
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let len = app.current_len();
                    if len > 0 {
                        app.selected = (app.selected + 1).min(len - 1);
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    app.selected = app.selected.saturating_sub(1);
                }
                KeyCode::Char('r') => app.refresh(),
                KeyCode::Char('v') => app.verify_selected(),
                _ => {}
            }
            // Keep the detail pane warm for the members view.
            if app.tab == Tab::Members
                && let Some(m) = app.members.get(app.selected)
            {
                app.detail = serde_json::to_string_pretty(m).unwrap_or_default();
            }
            if app.tab == Tab::Skills
                && let Some(s) = app.skill_rows.get(app.selected)
                && let Some(name) = s.get("name").and_then(Value::as_str)
                && let Ok(report) = ops::skill_verify(&app.cfg, &serde_json::json!({"skill": name}))
            {
                app.detail = serde_json::to_string_pretty(&report).unwrap_or_default();
            }
        }
    }
}
