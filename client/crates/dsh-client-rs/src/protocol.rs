use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{DshError, Result};

/// Exact WebSocket path carrying all multiplexed Typert Remote streams.
pub const REMOTE_STREAM_MUX_PATH: &str = "/api/remote.mux";

/// Exact Fetch path carrying raw streaming binary uploads.
pub const FILE_UPLOAD_PATH: &str = "/api/session/uploadFileBinary";

/// Exact Fetch path for authenticated Session ZIP archive export (`dsh-session-log-export`).
pub const SESSION_LOG_EXPORT_PATH: &str = "/api/session.export";

/// Exact Fetch path for authenticated Session Markdown transcript export (`dsh-session-log-export`).
pub const SESSION_MARKDOWN_EXPORT_PATH: &str = "/api/session.markdown";

/// Exact Fetch path for authenticated per-turn changed files summary (`workspace-changes`).
pub const CHANGED_FILES_PATH: &str = "/api/changes.summary";

/// Exact Fetch path for authenticated per-file unified diff comparison (`workspace-changes`).
pub const CHANGES_DIFF_PATH: &str = "/api/changes.diff";

/// Gateway-internal forwarded Cordis events stream endpoint.
pub const REMOTE_EVENT_STREAM_ENDPOINT: &str = "$events";

/// Gateway-internal unary endpoint returning a forwarded waterfall outcome.
pub const REMOTE_EVENT_RESULT_ENDPOINT: &str = "$events/result";

/// Validate a channel-relative endpoint against Host's `ENDPOINT_SEGMENT_PATTERN`.
pub fn validate_endpoint(endpoint: &str) -> Result<()> {
  if endpoint.is_empty() {
    return Err(DshError::InvalidEndpoint {
      endpoint: endpoint.to_string(),
      reason: "endpoint cannot be empty".to_string(),
    });
  }
  for segment in endpoint.split('/') {
    if segment.is_empty() || segment == "." || segment == ".." {
      return Err(DshError::InvalidEndpoint {
        endpoint: endpoint.to_string(),
        reason: "contains empty or relative path segment".to_string(),
      });
    }
    let valid = segment
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.' | b'-'));
    if !valid {
      return Err(DshError::InvalidEndpoint {
        endpoint: endpoint.to_string(),
        reason: format!("illegal character in segment {segment:?}"),
      });
    }
  }
  Ok(())
}

/// Standard `{ "args": { ... } }` wrapper required by Typert Gateway.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemotePayload {
  pub args: Value,
}

impl RemotePayload {
  /// Wrap a JSON object (or serialize a struct/map into a JSON object) as `{ args }`.
  pub fn from_args(args: Value) -> Result<Self> {
    if !args.is_object() {
      return Err(DshError::Protocol(
        "Typert payload.args must be a JSON object".to_string(),
      ));
    }
    Ok(Self { args })
  }

  /// Empty `{ "args": {} }` payload.
  pub fn empty() -> Self {
    Self {
      args: Value::Object(Map::new()),
    }
  }
}

/// Outbound HTTP unary RPC envelope (`packages/client/connection/src/rpc.ts`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientRequestEnvelope<'a> {
  #[serde(rename = "type")]
  pub kind: &'static str,
  pub rpc_id: &'a str,
  pub method: &'a str,
  pub payload: RemotePayload,
}

impl<'a> ClientRequestEnvelope<'a> {
  pub fn new(rpc_id: &'a str, method: &'a str, args: Value) -> Result<Self> {
    Ok(Self {
      kind: "client-request",
      rpc_id,
      method,
      payload: RemotePayload::from_args(args)?,
    })
  }
}

/// Structured RPC failure returned inside a `server-response` or WS `error` frame.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RpcFailure {
  pub code: String,
  pub message: String,
  pub details: Value,
}

impl RpcFailure {
  pub fn into_error(self) -> DshError {
    DshError::Rpc {
      code: self.code,
      message: self.message,
      details: self.details,
    }
  }
}

/// Result union inside a `server-response` envelope.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ServerResponseResult {
  Ok {
    ok: bool,
    #[serde(default)]
    value: Value,
  },
  Err {
    ok: bool,
    error: RpcFailure,
  },
}

/// Inbound HTTP unary RPC envelope (`packages/client/connection/src/rpc-schema.ts`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerResponseEnvelope {
  #[serde(rename = "type")]
  pub kind: String,
  pub rpc_id: String,
  pub result: Value,
  #[serde(default)]
  pub attachments: Option<Vec<WireAttachmentDescriptor>>,
}

/// Descriptor inside a `multipart/form-data` binary RPC response's `metadata` part.
#[derive(Debug, Clone, Deserialize)]
pub struct WireAttachmentDescriptor {
  pub path: Vec<JsonPathSegment>,
  pub codec: String,
  pub part: String,
}

/// One segment of a result-relative JSON path pointing to a binary attachment placeholder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(untagged)]
pub enum JsonPathSegment {
  Key(String),
  Index(usize),
}

/// One decoded binary attachment extracted from a `multipart/form-data` RPC response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryAttachment {
  pub path: Vec<JsonPathSegment>,
  pub bytes: Vec<u8>,
}

/// Decoded unary RPC response that may carry binary attachments alongside JSON metadata.
#[derive(Debug, Clone)]
pub struct BinaryRpcResponse {
  pub rpc_id: String,
  pub value: Value,
  pub attachments: Vec<BinaryAttachment>,
}

impl BinaryRpcResponse {
  /// Take attachment bytes at a simple key path (for example `&["data"]`).
  pub fn take_bytes_at(&mut self, keys: &[&str]) -> Option<Vec<u8>> {
    let pos = self.attachments.iter().position(|att| {
      att.path.len() == keys.len()
        && att
          .path
          .iter()
          .zip(keys.iter())
          .all(|(seg, expected)| matches!(seg, JsonPathSegment::Key(k) if k == expected))
    })?;
    Some(self.attachments.remove(pos).bytes)
  }
}

/// Validate and unwrap a parsed `ServerResponseEnvelope` for a given `expected_rpc_id`.
pub fn unwrap_server_response(
  envelope: ServerResponseEnvelope,
  expected_rpc_id: &str,
) -> Result<Value> {
  if envelope.kind != "server-response" {
    return Err(DshError::Protocol(format!(
      "expected server-response envelope, got {:?}",
      envelope.kind
    )));
  }
  if envelope.rpc_id != expected_rpc_id {
    return Err(DshError::Protocol(format!(
      "rpcId mismatch: sent {expected_rpc_id:?}, received {:?}",
      envelope.rpc_id
    )));
  }
  let obj = envelope
    .result
    .as_object()
    .ok_or_else(|| DshError::Protocol("server-response.result must be an object".to_string()))?;
  let ok = obj
    .get("ok")
    .and_then(Value::as_bool)
    .ok_or_else(|| DshError::Protocol("server-response.result.ok must be a boolean".to_string()))?;
  if ok {
    Ok(obj.get("value").cloned().unwrap_or(Value::Null))
  } else {
    let err_val = obj
      .get("error")
      .cloned()
      .ok_or_else(|| DshError::Protocol("failed server-response missing error object".to_string()))?;
    let failure: RpcFailure = serde_json::from_value(err_val)?;
    Err(failure.into_error())
  }
}

/// Parse a `multipart/form-data` binary RPC response emitted by `packages/client/connection/src/rpc-host.ts`.
pub fn parse_multipart_rpc_response(
  content_type: &str,
  body: &[u8],
  expected_rpc_id: &str,
) -> Result<BinaryRpcResponse> {
  let boundary = extract_multipart_boundary(content_type)?;
  let mut parts = parse_multipart_parts(body, &boundary)?;

  let metadata_bytes = parts.remove("metadata").ok_or_else(|| {
    DshError::Multipart("multipart RPC response missing 'metadata' part".to_string())
  })?;
  let envelope: ServerResponseEnvelope = serde_json::from_slice(&metadata_bytes)
    .map_err(|err| DshError::Multipart(format!("invalid metadata JSON: {err}")))?;
  let descriptors = envelope.attachments.clone().ok_or_else(|| {
    DshError::Multipart("multipart RPC response missing 'attachments' array".to_string())
  })?;
  if descriptors.is_empty() {
    return Err(DshError::Multipart(
      "multipart RPC response attachments array is empty".to_string(),
    ));
  }
  let rpc_id = envelope.rpc_id.clone();
  let value = unwrap_server_response(envelope, expected_rpc_id)?;

  let mut attachments = Vec::with_capacity(descriptors.len());
  for descriptor in descriptors {
    if descriptor.codec != "bytes" {
      return Err(DshError::Multipart(format!(
        "unsupported attachment codec {:?}",
        descriptor.codec
      )));
    }
    let bytes = parts.remove(&descriptor.part).ok_or_else(|| {
      DshError::Multipart(format!(
        "missing binary attachment part {:?}",
        descriptor.part
      ))
    })?;
    verify_null_placeholder(&value, &descriptor.path)?;
    attachments.push(BinaryAttachment {
      path: descriptor.path,
      bytes,
    });
  }

  if !parts.is_empty() {
    return Err(DshError::Multipart(format!(
      "unexpected extra multipart fields: {:?}",
      parts.keys().collect::<Vec<_>>()
    )));
  }

  Ok(BinaryRpcResponse {
    rpc_id,
    value,
    attachments,
  })
}

fn verify_null_placeholder(root: &Value, path: &[JsonPathSegment]) -> Result<()> {
  let mut current = root;
  for segment in path {
    current = match (current, segment) {
      (Value::Object(map), JsonPathSegment::Key(key)) => map.get(key).ok_or_else(|| {
        DshError::Multipart(format!("attachment path key {key:?} not found in metadata"))
      })?,
      (Value::Array(items), JsonPathSegment::Index(idx)) => items.get(*idx).ok_or_else(|| {
        DshError::Multipart(format!(
          "attachment path index {idx} out of bounds in metadata"
        ))
      })?,
      _ => {
        return Err(DshError::Multipart(format!(
          "attachment path segment {segment:?} does not match JSON container"
        )));
      }
    };
  }
  if !current.is_null() {
    return Err(DshError::Multipart(
      "attachment path target in metadata must be null placeholder".to_string(),
    ));
  }
  Ok(())
}

fn extract_multipart_boundary(content_type: &str) -> Result<String> {
  for param in content_type.split(';').skip(1) {
    let trimmed = param.trim();
    if let Some((key, val)) = trimmed.split_once('=')
      && key.trim().eq_ignore_ascii_case("boundary")
    {
      let unquoted = val.trim().trim_matches('"').trim();
      if !unquoted.is_empty() {
        return Ok(unquoted.to_string());
      }
    }
  }
  Err(DshError::Multipart(format!(
    "missing multipart boundary in Content-Type {content_type:?}"
  )))
}

fn parse_multipart_parts(body: &[u8], boundary: &str) -> Result<HashMap<String, Vec<u8>>> {
  let delimiter = format!("--{boundary}");
  let delimiter_bytes = delimiter.as_bytes();
  let mut parts = HashMap::new();

  let mut cursor = find_subslice(body, delimiter_bytes).ok_or_else(|| {
    DshError::Multipart("multipart opening boundary not found in body".to_string())
  })?;

  loop {
    cursor += delimiter_bytes.len();
    if body.get(cursor..cursor + 2) == Some(b"--") {
      break;
    }
    // Skip CRLF or LF after boundary line.
    if body.get(cursor..cursor + 2) == Some(b"\r\n") {
      cursor += 2;
    } else if body.get(cursor..cursor + 1) == Some(b"\n") {
      cursor += 1;
    } else {
      return Err(DshError::Multipart(
        "malformed line ending after multipart boundary".to_string(),
      ));
    }

    let remaining = body.get(cursor..).unwrap_or(&[]);
    let (header_end, sep_len) = if let Some(pos) = find_subslice(remaining, b"\r\n\r\n") {
      (pos, 4)
    } else if let Some(pos) = find_subslice(remaining, b"\n\n") {
      (pos, 2)
    } else {
      return Err(DshError::Multipart(
        "multipart part missing header/body separator".to_string(),
      ));
    };

    let headers_raw = std::str::from_utf8(&remaining[..header_end])
      .map_err(|err| DshError::Multipart(format!("multipart headers not UTF-8: {err}")))?;
    let name = extract_part_name(headers_raw)?;

    let data_start = cursor + header_end + sep_len;
    let after_headers = body.get(data_start..).unwrap_or(&[]);
    // Find next boundary preceded by CRLF or LF.
    let (data_len, next_boundary_offset) = find_next_boundary(after_headers, delimiter_bytes)
      .ok_or_else(|| DshError::Multipart("unterminated multipart part".to_string()))?;

    let part_bytes = after_headers[..data_len].to_vec();
    if parts.insert(name.clone(), part_bytes).is_some() {
      return Err(DshError::Multipart(format!(
        "duplicate multipart field name {name:?}"
      )));
    }
    cursor = data_start + next_boundary_offset;
  }

  Ok(parts)
}

fn find_next_boundary(slice: &[u8], delimiter: &[u8]) -> Option<(usize, usize)> {
  let mut search_from = 0usize;
  while let Some(rel) = find_subslice(&slice[search_from..], delimiter) {
    let idx = search_from + rel;
    if idx >= 2 && &slice[idx - 2..idx] == b"\r\n" {
      return Some((idx - 2, idx));
    }
    if idx >= 1 && &slice[idx - 1..idx] == b"\n" {
      return Some((idx - 1, idx));
    }
    if idx == 0 {
      return Some((0, 0));
    }
    search_from = idx + 1;
  }
  None
}

fn extract_part_name(headers: &str) -> Result<String> {
  for line in headers.lines() {
    if let Some((key, val)) = line.split_once(':')
      && key.trim().eq_ignore_ascii_case("content-disposition")
    {
      for segment in val.split(';') {
        let trimmed = segment.trim();
        if let Some((param, raw)) = trimmed.split_once('=')
          && param.trim().eq_ignore_ascii_case("name")
        {
          let name = raw.trim().trim_matches('"');
          if !name.is_empty() {
            return Ok(name.to_string());
          }
        }
      }
    }
  }
  Err(DshError::Multipart(
    "multipart part missing Content-Disposition name parameter".to_string(),
  ))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
  if needle.is_empty() || needle.len() > haystack.len() {
    return None;
  }
  haystack
    .windows(needle.len())
    .position(|window| window == needle)
}

/// 4 client-to-host text frames on `/api/remote.mux` (`stream-protocol.ts`).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MuxClientMessage {
  Open {
    #[serde(rename = "streamId")]
    stream_id: String,
    endpoint: String,
    payload: RemotePayload,
  },
  Item {
    #[serde(rename = "streamId")]
    stream_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
  },
  End {
    #[serde(rename = "streamId")]
    stream_id: String,
  },
  Cancel {
    #[serde(rename = "streamId")]
    stream_id: String,
  },
}

/// 3 host-to-client text frames on `/api/remote.mux` (`stream-protocol.ts`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MuxServerMessage {
  Item {
    #[serde(rename = "streamId")]
    stream_id: String,
    #[serde(default)]
    value: Value,
  },
  Error {
    #[serde(rename = "streamId")]
    stream_id: String,
    error: RpcFailure,
  },
  End {
    #[serde(rename = "streamId")]
    stream_id: String,
  },
}

/// Stable Host facts emitted inside the opening `$events` `ready` frame.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteEventHostInfo {
  pub home: String,
}

/// Downlink frames emitted by the Gateway-internal `$events` stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum RemoteEventDownlinkFrame {
  Ready {
    #[serde(rename = "clientId")]
    client_id: String,
    host: RemoteEventHostInfo,
  },
  Emit {
    event: String,
    args: Vec<Value>,
  },
  Waterfall {
    event: String,
    #[serde(rename = "eventId")]
    event_id: String,
    #[serde(rename = "agentId")]
    agent_id: String,
    request: Value,
  },
  Cancel {
    #[serde(rename = "eventId")]
    event_id: String,
  },
}

/// Rejection payload carried by `$events/result` when a client rejects a waterfall.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteEventRejection {
  pub name: String,
  pub message: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub code: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub details: Option<Value>,
}

/// Settlement outcome submitted to `$events/result`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RemoteEventOutcome {
  Next,
  Result {
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
  },
  Rejected {
    error: RemoteEventRejection,
  },
}

/// Wire arguments object for `POST /api/$events/result`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEventResultArgs {
  pub client_id: String,
  pub event_id: String,
  pub outcome: RemoteEventOutcome,
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn validates_endpoints_strictly() {
    assert!(validate_endpoint("session/list").is_ok());
    assert!(validate_endpoint("$events").is_ok());
    assert!(validate_endpoint("$events/result").is_ok());
    assert!(validate_endpoint("").is_err());
    assert!(validate_endpoint("session//list").is_err());
    assert!(validate_endpoint("../etc/passwd").is_err());
    assert!(validate_endpoint("session/list?a=1").is_err());
  }

  #[test]
  fn parses_multipart_binary_response_with_embedded_crlf() {
    let boundary = "----dshTestBoundary123";
    let metadata = json!({
      "type": "server-response",
      "rpcId": "rpc-1",
      "result": {
        "ok": true,
        "value": {
          "absolutePath": "/workspaces/a.bin",
          "version": "v1",
          "offset": 0,
          "data": null,
          "eof": true
        }
      },
      "attachments": [
        { "path": ["data"], "codec": "bytes", "part": "bytes-0" }
      ]
    })
    .to_string();
    let payload_bytes: &[u8] = b"\x00\x01\r\nhello\n--not-boundary\r\n\xff";

    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"metadata\"\r\n\r\n");
    body.extend_from_slice(metadata.as_bytes());
    body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
      b"Content-Disposition: form-data; name=\"bytes-0\"; filename=\"blob\"\r\nContent-Type: application/octet-stream\r\n\r\n",
    );
    body.extend_from_slice(payload_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let content_type = format!("multipart/form-data; boundary={boundary}");
    let mut parsed = parse_multipart_rpc_response(&content_type, &body, "rpc-1").unwrap();
    assert_eq!(parsed.rpc_id, "rpc-1");
    assert_eq!(parsed.value["version"], "v1");
    let extracted = parsed.take_bytes_at(&["data"]).unwrap();
    assert_eq!(extracted, payload_bytes);
  }

  #[test]
  fn serializes_mux_client_frames_with_exact_keys() {
    let open = MuxClientMessage::Open {
      stream_id: "s-1".into(),
      endpoint: "$events".into(),
      payload: RemotePayload::empty(),
    };
    let val = serde_json::to_value(&open).unwrap();
    assert_eq!(
      val,
      json!({
        "type": "open",
        "streamId": "s-1",
        "endpoint": "$events",
        "payload": { "args": {} }
      })
    );

    let cancel = MuxClientMessage::Cancel {
      stream_id: "s-1".into(),
    };
    assert_eq!(
      serde_json::to_value(&cancel).unwrap(),
      json!({ "type": "cancel", "streamId": "s-1" })
    );
  }
}
