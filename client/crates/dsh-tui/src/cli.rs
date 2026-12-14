//! Headless CLI subcommands for scripting, SSH/tmux pipelines, and single-turn prompts.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dsh_client_rs::{
  ApprovalOutcome, ApprovalRequestPayload, DshClient, KnownStreamChunk, PromptContentPart,
  PromptMode, RemoteEventDownlinkFrame, SessionAddress, SessionAssistantStreamFrame,
  SessionCreateRequest, SessionFollowFrame, SessionFollowRequest, SessionListRequest,
  SessionPromptRequest, SessionSummary, StreamChunk,
};
use serde_json::Value;
use uuid::Uuid;

use crate::config::ResolvedTarget;

/// Format a human-friendly session title falling back to a short session ID.
pub fn display_session_title(session: &SessionSummary) -> String {
  if let Some(title) = session
    .projections
    .as_ref()
    .and_then(|p| p.values.get("title"))
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|t| !t.is_empty())
  {
    return title.to_string();
  }
  let short: String = session.session_id.chars().take(12).collect();
  format!("Session {short}")
}

/// Probe `/healthz` and print server readiness + latency.
pub async fn run_health(target: &ResolvedTarget) -> Result<(), String> {
  let client = target.build_client()?;
  let started = Instant::now();
  let status = client
    .healthz()
    .await
    .map_err(|err| format!("healthz failed for {}: {err}", target.base_url))?;
  let elapsed_ms = started.elapsed().as_millis();
  println!(
    "target={} ok={} ready={} mode={} latency={}ms",
    target.base_url,
    status.ok,
    status.ready,
    status.mode.as_deref().unwrap_or("unknown"),
    elapsed_ms
  );
  client.close();
  Ok(())
}

/// List remote sessions (`session/list`).
pub async fn run_sessions(
  target: &ResolvedTarget,
  limit: usize,
  as_json: bool,
) -> Result<(), String> {
  let client = target.build_client()?;
  let list = client
    .list_sessions(SessionListRequest::default())
    .await
    .map_err(|err| format!("session/list failed: {err}"))?;
  client.close();

  let items: Vec<&SessionSummary> = list.items.iter().take(limit).collect();
  if as_json {
    let text = serde_json::to_string_pretty(&items)
      .map_err(|err| format!("failed to serialize sessions: {err}"))?;
    println!("{text}");
    return Ok(());
  }

  if items.is_empty() {
    println!("No remote sessions found on {}.", target.base_url);
    return Ok(());
  }
  println!("{:<36}  {:<7}  TITLE", "SESSION_ID", "STATUS");
  for s in items {
    let state = if s.running { "running" } else { "idle" };
    println!("{:<36}  {:<7}  {}", s.session_id, state, display_session_title(s));
  }
  Ok(())
}

/// Search across all remote sessions (`session/search`).
pub async fn run_search(
  target: &ResolvedTarget,
  query: String,
  as_json: bool,
) -> Result<(), String> {
  let trimmed = query.trim().to_string();
  if trimmed.is_empty() {
    return Err("search query must not be empty".to_string());
  }
  let client = target.build_client()?;
  let res = client
    .search_sessions(trimmed)
    .await
    .map_err(|err| format!("session/search failed: {err}"))?;
  client.close();

  if as_json {
    let text = serde_json::to_string_pretty(&res)
      .map_err(|err| format!("failed to serialize search results: {err}"))?;
    println!("{text}");
    return Ok(());
  }

  if res.items.is_empty() {
    println!("No matching sessions found.");
    return Ok(());
  }
  for item in &res.items {
    let snippet = item.snippet.split_whitespace().collect::<Vec<_>>().join(" ");
    println!("{}\n  {}", item.session_id, snippet);
  }
  if res.has_more {
    println!("(more matches truncated by server)");
  }
  Ok(())
}

/// Export a remote session as Markdown (`--format md`) or ZIP (`--format zip`).
pub async fn run_export(
  target: &ResolvedTarget,
  session_id: String,
  format: &str,
  out_path: Option<PathBuf>,
  include_descendants: bool,
) -> Result<(), String> {
  let client = target.build_client()?;
  match format.to_ascii_lowercase().as_str() {
    "md" | "markdown" => {
      let markdown = client
        .export_session_markdown(&session_id)
        .await
        .map_err(|err| format!("markdown export failed: {err}"))?;
      client.close();
      if let Some(path) = out_path {
        fs::write(&path, markdown)
          .map_err(|err| format!("failed to write '{}': {err}", path.display()))?;
        println!("Exported Markdown to {}", path.display());
      } else {
        print!("{markdown}");
      }
      Ok(())
    }
    "zip" => {
      let exported = client
        .export_session_zip(&session_id, include_descendants)
        .await
        .map_err(|err| format!("zip export failed: {err}"))?;
      client.close();
      let dest = out_path.unwrap_or_else(|| PathBuf::from(&exported.filename));
      fs::write(&dest, &exported.bytes)
        .map_err(|err| format!("failed to write '{}': {err}", dest.display()))?;
      println!("Exported ZIP ({} bytes) to {}", exported.bytes.len(), dest.display());
      Ok(())
    }
    other => {
      client.close();
      Err(format!("unsupported export format '{other}' (expected 'md' or 'zip')"))
    }
  }
}

/// Submit one prompt and stream the remote Agent turn to stdout.
pub async fn run_ask(
  target: &ResolvedTarget,
  session_id: Option<String>,
  workspace_id: Option<String>,
  auto_approve: bool,
  timeout_secs: u64,
  prompt: String,
) -> Result<(), String> {
  let trimmed = prompt.trim().to_string();
  if trimmed.is_empty() {
    return Err("prompt must not be empty".to_string());
  }

  let client = target.build_client()?;
  client
    .connect()
    .await
    .map_err(|err| format!("failed to connect /api/remote.mux on {}: {err}", target.base_url))?;

  let sid = match session_id {
    Some(existing) if !existing.trim().is_empty() => existing.trim().to_string(),
    _ => {
      let created = client
        .create_session(SessionCreateRequest {
          workspace_id,
          ..SessionCreateRequest::default()
        })
        .await
        .map_err(|err| format!("session/create failed: {err}"))?;
      eprintln!("[dsh-tui] session={}", created.session_id);
      created.session_id
    }
  };

  // Spawn background `$events` listener to answer approval requests during headless ask.
  let events_client = client.clone();
  let approval_task = tokio::spawn(async move {
    run_headless_approval_loop(events_client, auto_approve).await;
  });

  let mut follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      max_messages: Some(20),
      turn_window: None,
      activate: Some(true),
      assistant_stream: Some(true),
    })
    .await
    .map_err(|err| format!("session/follow failed: {err}"))?;

  // Wait for initial Snapshot baseline before sending prompt.
  let _ = tokio::time::timeout(Duration::from_secs(15), follow.next_item())
    .await
    .map_err(|_| "timed out waiting for session snapshot".to_string())?;

  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("cli-{}", Uuid::new_v4()),
      session_id: sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(trimmed)],
      client_time_zone: None,
    })
    .await
    .map_err(|err| format!("session/prompt failed: {err}"))?;

  let deadline = Instant::now() + Duration::from_secs(timeout_secs);
  let mut printed_stream_text = false;
  let mut stdout = io::stdout();

  while Instant::now() < deadline {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let next = tokio::select! {
      _ = tokio::signal::ctrl_c() => {
        eprintln!("\n[dsh-tui] interrupting remote turn...");
        let _ = client.cancel_session(&sid).await;
        break;
      }
      item = tokio::time::timeout(remaining, follow.next_item()) => item,
    };

    let Ok(Some(frame_res)) = next else {
      break;
    };
    let frame = frame_res.map_err(|err| format!("follow stream error: {err}"))?;
    match frame {
      SessionFollowFrame::AssistantStream {
        frame:
          SessionAssistantStreamFrame::Chunk {
            chunk: StreamChunk::Known(KnownStreamChunk::TextDelta { text, .. }),
            ..
          },
      } => {
        printed_stream_text = true;
        let _ = write!(stdout, "{text}");
        let _ = stdout.flush();
      }
      SessionFollowFrame::Event { event } => match event.kind.as_str() {
        "tool/call" => {
          let name = event
            .data
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("tool");
          eprintln!("\n[tool] calling {name}...");
        }
        "assistant/message" => {
          if !printed_stream_text {
            if let Some(text) = extract_assistant_text(&event.data) {
              let _ = writeln!(stdout, "{text}");
            }
          } else {
            let _ = writeln!(stdout);
          }
          printed_stream_text = false;
        }
        "turn/end" => {
          if printed_stream_text {
            let _ = writeln!(stdout);
          }
          break;
        }
        _ => {}
      },
      _ => {}
    }
  }

  approval_task.abort();
  client.close();
  Ok(())
}

async fn run_headless_approval_loop(client: DshClient, auto_approve: bool) {
  let Ok(mut events) = client.open_events().await else {
    return;
  };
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
          .map(|p| p.tool_name.as_str())
          .unwrap_or("unknown");
        let reason = parsed
          .as_ref()
          .and_then(|p| p.reason.as_deref())
          .unwrap_or("");
        let outcome = if auto_approve {
          eprintln!("\n[approval] auto-allowing tool '{tool_name}' ({reason})");
          ApprovalOutcome::AllowedOnce
        } else {
          eprintln!(
            "\n[approval] tool '{tool_name}' requested approval ({reason}). Re-run with --auto-approve or use `dsh-tui` interactive mode; rejecting."
          );
          ApprovalOutcome::Rejected
        };
        let _ = client.answer_approval(&client_id, &event_id, outcome).await;
      }
      _ => {}
    }
  }
}

/// Extract concatenated plain text from an `assistant/message` wire payload.
pub fn extract_assistant_text(data: &Value) -> Option<String> {
  let blocks = data
    .get("content")
    .or_else(|| data.get("message").and_then(|m| m.get("content")))
    .and_then(Value::as_array)?;
  let mut out = String::new();
  for block in blocks {
    if block.get("type").and_then(Value::as_str) == Some("text")
      && let Some(txt) = block.get("text").and_then(Value::as_str)
    {
      out.push_str(txt);
    }
  }
  if out.is_empty() { None } else { Some(out) }
}
