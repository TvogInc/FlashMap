use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};
use serde_json::Value;
use std::io::{self, Read, Write, stdout};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub fn run_top() -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let mut last_poll = None;
    let mut telemetry = Err("Daemon is not available at 127.0.0.1:7432".to_owned());

    loop {
        if last_poll.is_none_or(|last_poll: Instant| last_poll.elapsed() >= Duration::from_secs(1))
        {
            telemetry = read_telemetry();
            last_poll = Some(Instant::now());
        }
        terminal.draw(|frame| {
            let areas = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(5),
                    Constraint::Length(3),
                ])
                .split(frame.area());
            frame.render_widget(
                Paragraph::new("FlashMap Live Agent HUD")
                    .style(Style::default().fg(Color::Cyan))
                    .block(Block::default().borders(Borders::ALL).title("FlashMap")),
                areas[0],
            );
            let lines = match &telemetry {
                Ok(snapshot) => {
                    let tokens_saved = snapshot
                        .get("tokens_saved")
                        .and_then(Value::as_u64)
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| {
                            if snapshot
                                .get("tokens_saved_status")
                                .and_then(Value::as_str)
                                == Some("measurement_failed")
                            {
                                "unavailable (measurement failed)".to_owned()
                            } else {
                                "not measured yet".to_owned()
                            }
                        });
                    let measurements = snapshot
                        .get("tokens_saved_measurements")
                        .and_then(Value::as_u64)
                        .unwrap_or_default();
                    let mut lines = vec![
                        Line::from(format!(
                            "Daemon: online | Watcher: {} | Index refreshes: {}",
                            snapshot
                                .get("watcher_status")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown"),
                            snapshot
                                .get("index_refreshes")
                                .and_then(Value::as_u64)
                                .unwrap_or_default()
                        )),
                        Line::from(format!(
                            "Active calls: {} | Total calls: {} | Last: {:.3} ms | Average: {:.3} ms",
                            snapshot
                                .get("active_agent_calls")
                                .and_then(Value::as_u64)
                                .unwrap_or_default(),
                            snapshot
                                .get("total_agent_calls")
                                .and_then(Value::as_u64)
                                .unwrap_or_default(),
                            snapshot
                                .get("last_call_ms")
                                .and_then(Value::as_f64)
                                .unwrap_or_default(),
                            snapshot
                                .get("average_call_ms")
                                .and_then(Value::as_f64)
                                .unwrap_or_default()
                        )),
                        Line::from(format!(
                            "Tokens saved (selected inspections): {tokens_saved}"
                        )),
                        Line::from(format!(
                            "Source tokens: {} | Response tokens: {} | Measurements: {measurements}",
                            snapshot
                                .get("source_tokens_compared")
                                .and_then(Value::as_u64)
                                .unwrap_or_default(),
                            snapshot
                                .get("response_tokens_compared")
                                .and_then(Value::as_u64)
                                .unwrap_or_default()
                        )),
                    ];
                    if let Some(error) = snapshot
                        .get("token_savings_error")
                        .and_then(Value::as_str)
                    {
                        lines.push(Line::from(format!("Token savings error: {error}")));
                    }
                    if let Some(error) = snapshot
                        .get("last_refresh_error")
                        .and_then(Value::as_str)
                    {
                        lines.push(Line::from(format!("Last refresh error: {error}")));
                    }
                    lines
                }
                Err(error) => vec![
                    Line::from("Daemon: offline"),
                    Line::from(error.clone()),
                    Line::from("Start it with: flashmap daemon"),
                ],
            };
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title("Agent Activity"),
                ),
                areas[1],
            );
            frame.render_widget(
                Paragraph::new("Telemetry updates every second  |  Press q to quit")
                    .block(Block::default().borders(Borders::ALL)),
                areas[2],
            );
        })?;

        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && key.code == KeyCode::Char('q')
        {
            break;
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

fn read_telemetry() -> Result<Value, String> {
    let address = SocketAddr::from(([127, 0, 0, 1], 7432));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(200))
        .map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .map_err(|error| error.to_string())?;
    stream
        .write_all(b"GET /telemetry HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .map_err(|error| error.to_string())?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|error| error.to_string())?;
    let boundary = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "Telemetry endpoint returned an invalid HTTP response".to_owned())?;
    let headers = String::from_utf8_lossy(&response[..boundary]);
    if !headers
        .lines()
        .next()
        .is_some_and(|line| line.contains(" 200 "))
    {
        return Err("Telemetry endpoint did not return HTTP 200".to_owned());
    }
    serde_json::from_slice(&response[boundary + 4..]).map_err(|error| error.to_string())
}
