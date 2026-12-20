//! LSP base protocol: `Content-Length`-framed JSON-RPC messages.

use std::io::{self, BufRead, Read, Write};

use serde_json::Value;

/// The largest message body we accept (64 MiB).
const MAX_BODY: usize = 64 * 1024 * 1024;

pub enum ReadError {
    /// The stream failed or ended in the middle of a message.
    Io,
    /// A message arrived but its header or body was malformed. The stream is
    /// still usable.
    Json(String),
}

/// Read one message. `Ok(None)` at a clean end of input.
pub fn read(input: &mut impl BufRead) -> Result<Option<Value>, ReadError> {
    let mut length: Option<usize> = None;
    let mut saw_header = false;
    let mut line = String::new();
    loop {
        line.clear();
        let n = input.read_line(&mut line).map_err(|_| ReadError::Io)?;
        if n == 0 {
            if saw_header {
                return Err(ReadError::Io);
            }
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if saw_header {
                break;
            }
            // Stray blank line between messages.
            continue;
        }
        saw_header = true;
        if let Some((name, value)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok();
            }
        }
    }
    let Some(length) = length else {
        return Err(ReadError::Json(
            "missing or bad Content-Length header".into(),
        ));
    };
    if length > MAX_BODY {
        // Skip the body so the stream stays in sync.
        io::copy(&mut input.take(length as u64), &mut io::sink()).map_err(|_| ReadError::Io)?;
        return Err(ReadError::Json("message too large".into()));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body).map_err(|_| ReadError::Io)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| ReadError::Json(format!("invalid JSON: {e}")))
}

/// Write one message.
pub fn write(output: &mut impl Write, msg: &Value) -> io::Result<()> {
    let body = msg.to_string();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    output.flush()
}

/// A decoded JSON-RPC message.
pub enum Message {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Response,
}

impl Message {
    pub fn from_json(mut v: Value) -> Option<Message> {
        let obj = v.as_object_mut()?;
        let params = obj.remove("params").unwrap_or(Value::Null);
        let id = obj.remove("id");
        match (obj.get("method").and_then(Value::as_str), id) {
            (Some(method), Some(id)) if id.is_number() || id.is_string() => {
                Some(Message::Request {
                    id,
                    method: method.to_string(),
                    params,
                })
            }
            (Some(_), Some(_)) => None,
            (Some(method), None) => Some(Message::Notification {
                method: method.to_string(),
                params,
            }),
            (None, Some(_)) if obj.contains_key("result") || obj.contains_key("error") => {
                Some(Message::Response)
            }
            (None, _) => None,
        }
    }
}
