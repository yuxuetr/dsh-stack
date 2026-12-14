//! Pure-terminal CLI & interactive `ratatui` TUI client for self-hosted DeepSeek Harness API Server.

mod cli;
mod config;
mod tui;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::config::{default_hosts_path, load_hosts_file, resolve_target};

#[derive(Debug, Parser)]
#[command(
  name = "dsh-tui",
  about = "Terminal CLI & interactive TUI client for self-hosted DeepSeek Harness API Server",
  version
)]
struct Args {
  /// Select a named host profile from ~/.config/dsh-client/hosts.json (id or name)
  #[arg(long, global = true)]
  host: Option<String>,

  /// Override server URL (e.g. https://dsh.example.com or http://127.0.0.1:23080)
  #[arg(long, env = "DSH_SERVER_URL", global = true)]
  url: Option<String>,

  /// Override Bearer token (otherwise loaded from hosts.json / macOS Keychain)
  #[arg(long, env = "DSH_API_TOKEN", global = true, hide_env_values = true)]
  token: Option<String>,

  /// Bypass system proxy for HTTP/WSS requests
  #[arg(long, global = true)]
  bypass_proxy: bool,

  /// Custom hosts.json path (defaults to ~/.config/dsh-client/hosts.json)
  #[arg(long, global = true)]
  config: Option<PathBuf>,

  #[command(subcommand)]
  command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
  /// Launch interactive ratatui terminal UI (default when no subcommand is provided)
  Tui {
    /// Open an existing session immediately
    #[arg(long)]
    session: Option<String>,
  },
  /// Probe server /healthz readiness and latency
  Health,
  /// List remote sessions
  Sessions {
    /// Maximum sessions to display
    #[arg(long, default_value_t = 30)]
    limit: usize,
    /// Print raw JSON output
    #[arg(long)]
    json: bool,
  },
  /// Search across all remote session contents (`session/search`)
  Search {
    /// Search query string
    query: String,
    /// Print raw JSON output
    #[arg(long)]
    json: bool,
  },
  /// Send a single prompt and stream the remote Agent response
  Ask {
    /// Target an existing session ID (creates a new session when omitted)
    #[arg(long)]
    session: Option<String>,
    /// Attach newly created session to a workspace ID
    #[arg(long)]
    workspace: Option<String>,
    /// Automatically approve tool approval requests in headless mode
    #[arg(long)]
    auto_approve: bool,
    /// Maximum wait seconds for the turn to complete
    #[arg(long, default_value_t = 120)]
    timeout: u64,
    /// Prompt text
    prompt: Vec<String>,
  },
  /// Export a session transcript as Markdown or ZIP archive
  Export {
    /// Session ID to export
    session_id: String,
    /// Output format: md | zip
    #[arg(long, default_value = "md")]
    format: String,
    /// Output file path (prints Markdown to stdout when omitted)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Include subagent descendant logs when exporting ZIP
    #[arg(long)]
    descendants: bool,
  },
}

#[tokio::main]
async fn main() -> ExitCode {
  let args = Args::parse();
  let config_path = args.config.or_else(default_hosts_path);
  let store = config_path
    .as_deref()
    .map(load_hosts_file)
    .unwrap_or_default();
  let bypass_override = args.bypass_proxy.then_some(true);
  let target = resolve_target(
    &store,
    args.host.as_deref(),
    args.url.as_deref(),
    args.token.as_deref(),
    bypass_override,
  );

  let result = match args.command.unwrap_or(Commands::Tui { session: None }) {
    Commands::Tui { session } => tui::run_tui(&target, session).await,
    Commands::Health => cli::run_health(&target).await,
    Commands::Sessions { limit, json } => cli::run_sessions(&target, limit, json).await,
    Commands::Search { query, json } => cli::run_search(&target, query, json).await,
    Commands::Ask {
      session,
      workspace,
      auto_approve,
      timeout,
      prompt,
    } => {
      cli::run_ask(
        &target,
        session,
        workspace,
        auto_approve,
        timeout,
        prompt.join(" "),
      )
      .await
    }
    Commands::Export {
      session_id,
      format,
      out,
      descendants,
    } => cli::run_export(&target, session_id, &format, out, descendants).await,
  };

  match result {
    Ok(()) => ExitCode::SUCCESS,
    Err(err) => {
      eprintln!("error: {err}");
      ExitCode::FAILURE
    }
  }
}
