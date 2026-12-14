//! Interactive `ratatui` + `crossterm` terminal workbench over `dsh-client-rs`.
//!
//! Features session rail switching, streaming chat rendering, keyboard navigation,
//! and an interactive tool-approval modal overlay (`y` allow / `n` reject).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
  EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use dsh_client_rs::{
  ApprovalOutcome, ApprovalRequestPayload, ConnectionState, DshClient, KnownStreamChunk,
  PromptContentPart, PromptMode, RemoteEventDownlinkFrame, SessionAddress,
  SessionAssistantEndOutcome, SessionAssistantStreamFrame, SessionCreateRequest,
  SessionFollowFrame, SessionFollowRequest, SessionListRequest, SessionPromptRequest,
  SessionSummary, SessionWireEvent, StreamChunk,
};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::cli::{display_session_title, extract_assistant_text};
use crate::config::ResolvedTarget;

/// Keyboard focus region in the TUI layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
  Sessions,
  Chat,
  Input,
}

/// One rendered message line item in the chat pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatItem {
  pub role: String,
  pub text: String,
}

/// Pending tool approval received over `$events`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApprovalItem {
  pub client_id: String,
  pub event_id: String,
  pub tool_name: String,
  pub reason: String,
}

/// Pure UI state model for the interactive TUI (testable with `ratatui::backend::TestBackend`).
#[derive(Debug, Clone)]
pub struct TuiApp {
  pub host_label: String,
  pub connection_status: String,
  pub sessions: Vec<SessionSummary>,
  pub selected_session_idx: usize,
  pub active_session_id: Option<String>,
  pub messages: Vec<ChatItem>,
  pub streaming_text: String,
  pub running: bool,
  pub input: String,
  pub focus: FocusPane,
  pub scroll_offset: u16,
  pub status_notice: String,
  pub pending_approvals: Vec<PendingApprovalItem>,
  pub should_quit: bool,
}

impl TuiApp {
  pub fn new(host_label: String) -> Self {
    Self {
      host_label,
      connection_status: "Connecting".to_string(),
      sessions: Vec::new(),
      selected_session_idx: 0,
      active_session_id: None,
      messages: Vec::new(),
      streaming_text: String::new(),
      running: false,
      input: String::new(),
      focus: FocusPane::Sessions,
      scroll_offset: 0,
      status_notice: "Tab 切换焦点 · i 输入 · n 新建会话 · r 刷新 · q 退出".to_string(),
      pending_approvals: Vec::new(),
      should_quit: false,
    }
  }

  pub fn select_next_session(&mut self) {
    if !self.sessions.is_empty() {
      self.selected_session_idx = (self.selected_session_idx + 1) % self.sessions.len();
    }
  }

  pub fn select_prev_session(&mut self) {
    if !self.sessions.is_empty() {
      self.selected_session_idx = if self.selected_session_idx == 0 {
        self.sessions.len() - 1
      } else {
        self.selected_session_idx - 1
      };
    }
  }

  pub fn selected_session_id(&self) -> Option<String> {
    self
      .sessions
      .get(self.selected_session_idx)
      .map(|s| s.session_id.clone())
  }

  pub fn cycle_focus(&mut self) {
    self.focus = match self.focus {
      FocusPane::Sessions => FocusPane::Chat,
      FocusPane::Chat => FocusPane::Input,
      FocusPane::Input => FocusPane::Sessions,
    };
  }

  pub fn apply_follow_frame(&mut self, frame: SessionFollowFrame) {
    match frame {
      SessionFollowFrame::Snapshot {
        records,
        assistant_stream,
        ..
      } => {
        self.messages.clear();
        self.streaming_text.clear();
        self.running = false;
        self.scroll_offset = 0;
        for rec in records {
          self.ingest_wire_event(&rec.event);
        }
        if let Some(baseline) = assistant_stream
          && let Some(active) = baseline.active_attempt
        {
          self.running = true;
          for raw in active.stream {
            if let Ok(StreamChunk::Known(KnownStreamChunk::TextDelta { text, .. })) =
              serde_json::from_value::<StreamChunk>(raw)
            {
              self.streaming_text.push_str(&text);
            }
          }
        }
      }
      SessionFollowFrame::Event { event } => {
        self.ingest_wire_event(&event);
      }
      SessionFollowFrame::AssistantStream { frame } => match frame {
        SessionAssistantStreamFrame::Start { .. } => {
          self.running = true;
          self.streaming_text.clear();
        }
        SessionAssistantStreamFrame::Chunk { chunk, .. } => {
          self.running = true;
          if let StreamChunk::Known(KnownStreamChunk::TextDelta { text, .. }) = chunk {
            self.streaming_text.push_str(&text);
          }
        }
        SessionAssistantStreamFrame::End { outcome, .. } => {
          if matches!(
            outcome,
            SessionAssistantEndOutcome::Committed { .. } | SessionAssistantEndOutcome::Abandoned
          ) {
            self.streaming_text.clear();
          }
        }
      },
    }
  }

  fn ingest_wire_event(&mut self, event: &SessionWireEvent) {
    match event.kind.as_str() {
      "turn/start" => self.running = true,
      "turn/end" => {
        self.running = false;
        self.streaming_text.clear();
      }
      "user/message" => {
        if let Some(text) = extract_user_text(&event.data) {
          self.messages.push(ChatItem {
            role: "You".to_string(),
            text,
          });
        }
      }
      "assistant/message" => {
        self.streaming_text.clear();
        if let Some(text) = extract_assistant_text(&event.data) {
          self.messages.push(ChatItem {
            role: "Assistant".to_string(),
            text,
          });
        }
      }
      "tool/call" => {
        let name = event
          .data
          .get("name")
          .and_then(Value::as_str)
          .unwrap_or("tool");
        self.messages.push(ChatItem {
          role: "Tool".to_string(),
          text: format!("calling {name}"),
        });
      }
      "tool/result" => {
        let is_err = event
          .data
          .get("isError")
          .and_then(Value::as_bool)
          .unwrap_or(false);
        let summary = if is_err { "error" } else { "ok" };
        self.messages.push(ChatItem {
          role: "Result".to_string(),
          text: format!("tool result ({summary})"),
        });
      }
      _ => {}
    }
  }
}

fn extract_user_text(data: &Value) -> Option<String> {
  let content = data
    .get("content")
    .or_else(|| data.get("message").and_then(|m| m.get("content")))?;
  if let Some(s) = content.as_str() {
    let trimmed = s.trim();
    return (!trimmed.is_empty()).then(|| trimmed.to_string());
  }
  let arr = content.as_array()?;
  let mut parts = Vec::new();
  for item in arr {
    if item.get("type").and_then(Value::as_str) == Some("text")
      && let Some(t) = item.get("text").and_then(Value::as_str)
      && !t.trim().is_empty()
    {
      parts.push(t.trim().to_string());
    }
  }
  if parts.is_empty() {
    None
  } else {
    Some(parts.join("\n"))
  }
}

/// Render the full `TuiApp` frame (pure function for both live terminal and `TestBackend`).
pub fn render_tui(frame: &mut Frame<'_>, app: &TuiApp) {
  let root = Layout::default()
    .direction(Direction::Vertical)
    .constraints([
      Constraint::Length(3),
      Constraint::Min(8),
      Constraint::Length(2),
    ])
    .split(frame.area());

  // Header Bar
  let header_line = Line::from(vec![
    Span::styled(
      " DSH TUI ",
      Style::default()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD),
    ),
    Span::raw(" "),
    Span::styled(&app.host_label, Style::default().fg(Color::White)),
    Span::raw("  |  "),
    Span::styled(
      format!("[{}]", app.connection_status),
      Style::default().fg(if app.connection_status == "Connected" {
        Color::Green
      } else {
        Color::Yellow
      }),
    ),
    if app.running {
      Span::styled("  ● Running", Style::default().fg(Color::Cyan))
    } else {
      Span::styled("  ○ Idle", Style::default().fg(Color::DarkGray))
    },
    if !app.pending_approvals.is_empty() {
      Span::styled(
        format!("  ⚠ {} Approval(s)", app.pending_approvals.len()),
        Style::default()
          .fg(Color::Yellow)
          .add_modifier(Modifier::BOLD),
      )
    } else {
      Span::raw("")
    },
  ]);
  frame.render_widget(
    Paragraph::new(header_line).block(Block::default().borders(Borders::ALL).title("Connection")),
    root[0],
  );

  // Main Body: Left Sessions Rail + Right Chat & Composer
  let body = Layout::default()
    .direction(Direction::Horizontal)
    .constraints([Constraint::Length(30), Constraint::Min(30)])
    .split(root[1]);

  let session_border = if app.focus == FocusPane::Sessions {
    Style::default().fg(Color::Cyan)
  } else {
    Style::default().fg(Color::DarkGray)
  };
  let session_items: Vec<ListItem<'_>> = app
    .sessions
    .iter()
    .map(|s| {
      let marker = if app.active_session_id.as_deref() == Some(s.session_id.as_str()) {
        "▸ "
      } else {
        "  "
      };
      let run_dot = if s.running { "● " } else { "" };
      ListItem::new(format!("{marker}{run_dot}{}", display_session_title(s)))
    })
    .collect();
  let mut list_state = ListState::default();
  if !app.sessions.is_empty() {
    list_state.select(Some(app.selected_session_idx.min(app.sessions.len() - 1)));
  }
  frame.render_stateful_widget(
    List::new(session_items)
      .block(
        Block::default()
          .borders(Borders::ALL)
          .border_style(session_border)
          .title(format!("Sessions ({})", app.sessions.len())),
      )
      .highlight_style(
        Style::default()
          .bg(Color::DarkGray)
          .fg(Color::White)
          .add_modifier(Modifier::BOLD),
      ),
    body[0],
    &mut list_state,
  );

  let right = Layout::default()
    .direction(Direction::Vertical)
    .constraints([Constraint::Min(6), Constraint::Length(4)])
    .split(body[1]);

  let chat_border = if app.focus == FocusPane::Chat {
    Style::default().fg(Color::Cyan)
  } else {
    Style::default().fg(Color::DarkGray)
  };
  let mut chat_lines: Vec<Line<'_>> = Vec::new();
  if app.messages.is_empty() && app.streaming_text.is_empty() {
    chat_lines.push(Line::from(Span::styled(
      "选择一个左侧会话按 Enter 打开，或按 n 新建会话，按 i 输入指令。",
      Style::default().fg(Color::DarkGray),
    )));
  } else {
    for msg in &app.messages {
      let role_style = match msg.role.as_str() {
        "You" => Style::default()
          .fg(Color::Green)
          .add_modifier(Modifier::BOLD),
        "Assistant" => Style::default()
          .fg(Color::Cyan)
          .add_modifier(Modifier::BOLD),
        _ => Style::default().fg(Color::Yellow),
      };
      chat_lines.push(Line::from(Span::styled(format!("[{}]", msg.role), role_style)));
      for line in msg.text.lines() {
        chat_lines.push(Line::from(format!("  {line}")));
      }
      chat_lines.push(Line::from(""));
    }
    if !app.streaming_text.is_empty() {
      chat_lines.push(Line::from(Span::styled(
        "[Assistant · streaming]",
        Style::default()
          .fg(Color::Magenta)
          .add_modifier(Modifier::BOLD),
      )));
      for line in app.streaming_text.lines() {
        chat_lines.push(Line::from(format!("  {line}")));
      }
    }
  }
  frame.render_widget(
    Paragraph::new(chat_lines)
      .wrap(Wrap { trim: false })
      .scroll((app.scroll_offset, 0))
      .block(
        Block::default()
          .borders(Borders::ALL)
          .border_style(chat_border)
          .title(
            app
              .active_session_id
              .as_deref()
              .map(|id| format!("Transcript · {}", id.chars().take(12).collect::<String>()))
              .unwrap_or_else(|| "Transcript".to_string()),
          ),
      ),
    right[0],
  );

  let input_border = if app.focus == FocusPane::Input {
    Style::default().fg(Color::Green)
  } else {
    Style::default().fg(Color::DarkGray)
  };
  let input_title = if app.focus == FocusPane::Input {
    "Prompt [INSERT · Enter 发送 · Esc 返回]"
  } else {
    "Prompt [按 i 编辑]"
  };
  frame.render_widget(
    Paragraph::new(app.input.as_str())
      .wrap(Wrap { trim: false })
      .block(
        Block::default()
          .borders(Borders::ALL)
          .border_style(input_border)
          .title(input_title),
      ),
    right[1],
  );

  // Footer status bar
  frame.render_widget(
    Paragraph::new(app.status_notice.as_str()).style(Style::default().fg(Color::Gray)),
    root[2],
  );

  // Approval modal overlay when any remote `approval/request` is pending
  if let Some(approval) = app.pending_approvals.first() {
    let area = centered_rect(72, 42, frame.area());
    frame.render_widget(Clear, area);
    let modal_lines = vec![
      Line::from(vec![
        Span::styled("Tool: ", Style::default().add_modifier(Modifier::BOLD)),
        Span::styled(&approval.tool_name, Style::default().fg(Color::Yellow)),
      ]),
      Line::from(""),
      Line::from(if approval.reason.is_empty() {
        "(no reason provided)".to_string()
      } else {
        approval.reason.clone()
      }),
      Line::from(""),
      Line::from(Span::styled(
        "[y] 允许本次 (Allow Once)    [n] 拒绝 (Reject)",
        Style::default()
          .fg(Color::Cyan)
          .add_modifier(Modifier::BOLD),
      )),
    ];
    frame.render_widget(
      Paragraph::new(modal_lines)
        .wrap(Wrap { trim: false })
        .block(
          Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow))
            .title("Tool Execution Approval Required"),
        ),
      area,
    );
  }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
  let vertical = Layout::default()
    .direction(Direction::Vertical)
    .constraints([
      Constraint::Percentage((100 - percent_y) / 2),
      Constraint::Percentage(percent_y),
      Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(r);
  Layout::default()
    .direction(Direction::Horizontal)
    .constraints([
      Constraint::Percentage((100 - percent_x) / 2),
      Constraint::Percentage(percent_x),
      Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(vertical[1])[1]
}

enum BackendMsg {
  Connection(ConnectionState),
  Sessions(Vec<SessionSummary>),
  FollowFrame(String, Box<SessionFollowFrame>),
  ApprovalArrived(PendingApprovalItem),
  ApprovalCancelled(String),
  Notice(String),
}

/// RAII terminal guard guaranteeing raw mode and alternate screen are always restored on exit.
struct TerminalGuard;

impl TerminalGuard {
  fn enter() -> Result<Self, String> {
    enable_raw_mode().map_err(|err| format!("enable_raw_mode failed: {err}"))?;
    if let Err(err) = execute!(io::stdout(), EnterAlternateScreen) {
      let _ = disable_raw_mode();
      return Err(format!("EnterAlternateScreen failed: {err}"));
    }
    Ok(Self)
  }
}

impl Drop for TerminalGuard {
  fn drop(&mut self) {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
  }
}

/// Run the full interactive `ratatui` terminal client.
pub async fn run_tui(target: &ResolvedTarget, initial_session: Option<String>) -> Result<(), String> {
  let client = target.build_client()?;
  let _guard = TerminalGuard::enter()?;
  let backend = CrosstermBackend::new(io::stdout());
  let mut terminal =
    Terminal::new(backend).map_err(|err| format!("failed to initialize terminal: {err}"))?;

  let mut app = TuiApp::new(target.host_label.clone());
  let (tx, mut rx) = mpsc::unbounded_channel::<BackendMsg>();

  // Watch connection state
  {
    let mut conn_rx = client.subscribe_connection_state();
    let tx_conn = tx.clone();
    tokio::spawn(async move {
      let _ = tx_conn.send(BackendMsg::Connection(conn_rx.borrow().clone()));
      while conn_rx.changed().await.is_ok() {
        let _ = tx_conn.send(BackendMsg::Connection(conn_rx.borrow().clone()));
      }
    });
  }

  // Connect & fetch initial session list + `$events` stream
  {
    let c = client.clone();
    let tx_boot = tx.clone();
    tokio::spawn(async move {
      if let Err(err) = c.connect().await {
        let _ = tx_boot.send(BackendMsg::Notice(format!("连接失败：{err}")));
        return;
      }
      if let Ok(list) = c.list_sessions(SessionListRequest::default()).await {
        let _ = tx_boot.send(BackendMsg::Sessions(list.items));
      }
      if let Ok(mut events) = c.open_events().await {
        let mut client_id = String::new();
        while let Some(Ok(frame)) = events.next_item().await {
          match frame {
            RemoteEventDownlinkFrame::Ready { client_id: cid, .. } => {
              client_id = cid;
            }
            RemoteEventDownlinkFrame::Waterfall {
              event,
              event_id,
              request,
              ..
            } if event == "approval/request" && !client_id.is_empty() => {
              let parsed = serde_json::from_value::<ApprovalRequestPayload>(request).ok();
              let tool_name = parsed
                .as_ref()
                .map(|p| p.tool_name.clone())
                .unwrap_or_else(|| "unknown".to_string());
              let reason = parsed
                .and_then(|p| p.reason)
                .unwrap_or_default();
              let _ = tx_boot.send(BackendMsg::ApprovalArrived(PendingApprovalItem {
                client_id: client_id.clone(),
                event_id,
                tool_name,
                reason,
              }));
            }
            RemoteEventDownlinkFrame::Cancel { event_id } => {
              let _ = tx_boot.send(BackendMsg::ApprovalCancelled(event_id));
            }
            _ => {}
          }
        }
      }
    });
  }

  let mut follow_handle: Option<JoinHandle<()>> = None;
  if let Some(init_sid) = initial_session {
    app.active_session_id = Some(init_sid.clone());
    follow_handle = Some(spawn_follow(client.clone(), init_sid, tx.clone()));
  }

  let stop_input = Arc::new(AtomicBool::new(false));
  let (key_tx, mut key_rx) = mpsc::unbounded_channel::<Event>();
  {
    let stop_flag = Arc::clone(&stop_input);
    std::thread::spawn(move || {
      while !stop_flag.load(Ordering::Relaxed) {
        if matches!(crossterm::event::poll(Duration::from_millis(50)), Ok(true))
          && let Ok(evt) = crossterm::event::read()
          && key_tx.send(evt).is_err()
        {
          break;
        }
      }
    });
  }

  let mut tick = tokio::time::interval(Duration::from_millis(80));

  while !app.should_quit {
    let _ = terminal.draw(|f| render_tui(f, &app));

    tokio::select! {
      _ = tick.tick() => {}
      Some(msg) = rx.recv() => {
        match msg {
          BackendMsg::Connection(st) => {
            app.connection_status = match st {
              ConnectionState::Connected { .. } => "Connected".to_string(),
              ConnectionState::Connecting => "Connecting".to_string(),
              ConnectionState::Reconnecting { attempt, .. } => format!("Reconnecting #{attempt}"),
              ConnectionState::Failed { .. } => "Failed".to_string(),
              ConnectionState::Disconnected | ConnectionState::Closed => "Disconnected".to_string(),
            };
          }
          BackendMsg::Sessions(items) => {
            let should_auto_open = app.active_session_id.is_none() && !items.is_empty();
            app.sessions = items;
            if app.selected_session_idx >= app.sessions.len() {
              app.selected_session_idx = 0;
            }
            if should_auto_open && let Some(first_sid) = app.selected_session_id() {
              app.active_session_id = Some(first_sid.clone());
              if let Some(h) = follow_handle.take() {
                h.abort();
              }
              follow_handle = Some(spawn_follow(client.clone(), first_sid, tx.clone()));
            }
          }
          BackendMsg::FollowFrame(sid, frame) => {
            if app.active_session_id.as_deref() == Some(sid.as_str()) {
              app.apply_follow_frame(*frame);
            }
          }
          BackendMsg::ApprovalArrived(item) => {
            app.pending_approvals.push(item);
          }
          BackendMsg::ApprovalCancelled(eid) => {
            app.pending_approvals.retain(|a| a.event_id != eid);
          }
          BackendMsg::Notice(n) => {
            app.status_notice = n;
          }
        }
      }
      Some(evt) = key_rx.recv() => {
        if let Event::Key(key) = evt {
          handle_key_event(key, &mut app, &client, &tx, &mut follow_handle);
        }
      }
    }
  }

  stop_input.store(true, Ordering::Relaxed);
  if let Some(h) = follow_handle {
    h.abort();
  }
  client.close();
  Ok(())
}

fn spawn_follow(
  client: DshClient,
  sid: String,
  tx: mpsc::UnboundedSender<BackendMsg>,
) -> JoinHandle<()> {
  tokio::spawn(async move {
    let req = SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      max_messages: Some(60),
      turn_window: None,
      activate: Some(true),
      assistant_stream: Some(true),
    };
    match client.follow_session(req).await {
      Ok(mut stream) => {
        while let Some(item) = stream.next_item().await {
          match item {
            Ok(frame) => {
              let _ = tx.send(BackendMsg::FollowFrame(sid.clone(), Box::new(frame)));
            }
            Err(err) => {
              let _ = tx.send(BackendMsg::Notice(format!("会话流中断：{err}")));
              break;
            }
          }
        }
      }
      Err(err) => {
        let _ = tx.send(BackendMsg::Notice(format!("订阅会话失败：{err}")));
      }
    }
  })
}

fn handle_key_event(
  key: KeyEvent,
  app: &mut TuiApp,
  client: &DshClient,
  tx: &mpsc::UnboundedSender<BackendMsg>,
  follow_handle: &mut Option<JoinHandle<()>>,
) {
  // Ctrl+C cancels running turn or quits
  if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
    if app.running && let Some(sid) = app.active_session_id.clone() {
      let c = client.clone();
      let tx_c = tx.clone();
      tokio::spawn(async move {
        let _ = c.cancel_session(&sid).await;
        let _ = tx_c.send(BackendMsg::Notice("已发送中断信号".to_string()));
      });
    } else {
      app.should_quit = true;
    }
    return;
  }

  // Approval modal intercepts `y` / `n`
  if let Some(pending) = app.pending_approvals.first().cloned() {
    match key.code {
      KeyCode::Char('y') | KeyCode::Char('Y') => {
        app.pending_approvals.remove(0);
        let c = client.clone();
        let tx_a = tx.clone();
        tokio::spawn(async move {
          let _ = c
            .answer_approval(pending.client_id, pending.event_id, ApprovalOutcome::AllowedOnce)
            .await;
          let _ = tx_a.send(BackendMsg::Notice(format!("已允许工具 {}", pending.tool_name)));
        });
        return;
      }
      KeyCode::Char('n') | KeyCode::Char('N') => {
        app.pending_approvals.remove(0);
        let c = client.clone();
        let tx_a = tx.clone();
        tokio::spawn(async move {
          let _ = c
            .answer_approval(pending.client_id, pending.event_id, ApprovalOutcome::Rejected)
            .await;
          let _ = tx_a.send(BackendMsg::Notice(format!("已拒绝工具 {}", pending.tool_name)));
        });
        return;
      }
      _ => return,
    }
  }

  if app.focus == FocusPane::Input {
    match key.code {
      KeyCode::Esc => app.focus = FocusPane::Chat,
      KeyCode::Tab => app.cycle_focus(),
      KeyCode::Backspace => {
        app.input.pop();
      }
      KeyCode::Enter => {
        let text = app.input.trim().to_string();
        if text.is_empty() {
          return;
        }
        let Some(sid) = app.active_session_id.clone() else {
          app.status_notice = "请先按 n 新建或选择一个会话".to_string();
          return;
        };
        app.input.clear();
        let c = client.clone();
        let tx_s = tx.clone();
        tokio::spawn(async move {
          let req = SessionPromptRequest {
            request_id: format!("tui-{}", Uuid::new_v4()),
            session_id: sid,
            mode: PromptMode::Queue,
            content: vec![PromptContentPart::text(text)],
            client_time_zone: None,
          };
          if let Err(err) = c.prompt_session(req).await {
            let _ = tx_s.send(BackendMsg::Notice(format!("发送失败：{err}")));
          }
        });
      }
      KeyCode::Char(ch) => app.input.push(ch),
      _ => {}
    }
    return;
  }

  match key.code {
    KeyCode::Char('q') => app.should_quit = true,
    KeyCode::Tab => app.cycle_focus(),
    KeyCode::Char('i') => app.focus = FocusPane::Input,
    KeyCode::Char('r') => {
      let c = client.clone();
      let tx_r = tx.clone();
      tokio::spawn(async move {
        if let Ok(list) = c.list_sessions(SessionListRequest::default()).await {
          let _ = tx_r.send(BackendMsg::Sessions(list.items));
          let _ = tx_r.send(BackendMsg::Notice("已刷新会话列表".to_string()));
        }
      });
    }
    KeyCode::Char('n') => {
      let c = client.clone();
      let tx_n = tx.clone();
      tokio::spawn(async move {
        if let Ok(created) = c.create_session(SessionCreateRequest::default()).await {
          if let Ok(list) = c.list_sessions(SessionListRequest::default()).await {
            let _ = tx_n.send(BackendMsg::Sessions(list.items));
          }
          let _ = tx_n.send(BackendMsg::Notice(format!("已创建会话 {}", created.session_id)));
        }
      });
    }
    KeyCode::Down | KeyCode::Char('j') => match app.focus {
      FocusPane::Sessions => app.select_next_session(),
      FocusPane::Chat => app.scroll_offset = app.scroll_offset.saturating_add(1),
      FocusPane::Input => {}
    },
    KeyCode::Up | KeyCode::Char('k') => match app.focus {
      FocusPane::Sessions => app.select_prev_session(),
      FocusPane::Chat => app.scroll_offset = app.scroll_offset.saturating_sub(1),
      FocusPane::Input => {}
    },
    KeyCode::PageDown => {
      app.scroll_offset = app.scroll_offset.saturating_add(8);
    }
    KeyCode::PageUp => {
      app.scroll_offset = app.scroll_offset.saturating_sub(8);
    }
    KeyCode::Enter if app.focus == FocusPane::Sessions => {
      if let Some(sid) = app.selected_session_id() {
        app.active_session_id = Some(sid.clone());
        app.messages.clear();
        app.streaming_text.clear();
        if let Some(h) = follow_handle.take() {
          h.abort();
        }
        *follow_handle = Some(spawn_follow(client.clone(), sid, tx.clone()));
        app.focus = FocusPane::Chat;
      }
    }
    _ => {}
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use ratatui::backend::TestBackend;
  use serde_json::json;

  #[test]
  fn tui_renders_sessions_streaming_chat_and_approval_modal() {
    let mut app = TuiApp::new("Remote Cloud (https://dsh.example.com)".to_string());
    app.connection_status = "Connected".to_string();
    app.active_session_id = Some("sess-demo-123456".to_string());
    app.apply_follow_frame(SessionFollowFrame::Event {
      event: SessionWireEvent {
        kind: "user/message".to_string(),
        seq: 1,
        time: 100,
        data: json!({ "content": "运行 cargo test" }),
        ignorable: None,
        source_event_seqs: None,
        surface_op: None,
      },
    });
    app.apply_follow_frame(SessionFollowFrame::AssistantStream {
      frame: SessionAssistantStreamFrame::Chunk {
        attempt_id: "att-1".to_string(),
        revision: 1,
        index: 0,
        time: 101,
        chunk: StreamChunk::Known(KnownStreamChunk::TextDelta {
          index: 0,
          text: "正在执行测试...".to_string(),
        }),
      },
    });
    app.pending_approvals.push(PendingApprovalItem {
      client_id: "c1".to_string(),
      event_id: "e1".to_string(),
      tool_name: "shell_exec".to_string(),
      reason: "cargo test".to_string(),
    });

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
      .draw(|f| render_tui(f, &app))
      .expect("draw tui frame");

    let buffer = terminal.backend().buffer();
    let mut rendered = String::new();
    for y in 0..buffer.area.height {
      for x in 0..buffer.area.width {
        rendered.push_str(buffer[(x, y)].symbol());
      }
      rendered.push('\n');
    }
    assert!(rendered.contains("DSH TUI"), "missing header title");
    assert!(rendered.contains("Connected"), "missing connected badge");
    assert!(
      rendered.contains("Tool Execution Approval Required"),
      "missing approval modal"
    );
    assert!(rendered.contains("shell_exec"), "missing tool name in modal");
  }
}
