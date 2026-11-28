/// Default maximum request body size: 8 MiB.
pub const DEFAULT_BODY_LIMIT_BYTES: usize = 8 * 1024 * 1024;
/// Default maximum request head size: 64 KiB.
pub const DEFAULT_HEADER_LIMIT_BYTES: usize = 64 * 1024;
/// Default maximum idle time while bytes of one request are being received.
pub const DEFAULT_IDLE_TIMEOUT_MS: u64 = 60_000;
/// Default maximum total time to receive one complete request.
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 40;
/// Default idle time between requests on one persistent HTTP connection.
pub const DEFAULT_KEEP_ALIVE_TIMEOUT_SECS: u64 = 60;
/// Default maximum number of HTTP requests handled on one connection.
pub const DEFAULT_MAX_REQUESTS_PER_CONNECTION: usize = 20;
/// Default maximum request-line size: 10 KiB.
pub const DEFAULT_REQUEST_LINE_LIMIT_BYTES: usize = 10 * 1024;
/// Default maximum request-target size: 8 KiB.
pub const DEFAULT_URI_LIMIT_BYTES: usize = 8 * 1024;
/// Default maximum number of request headers.
pub const DEFAULT_MAX_HEADERS: usize = 100;
/// Default maximum time to receive request headers.
pub const DEFAULT_HEADER_READ_TIMEOUT_SECS: u64 = 10;
/// Default maximum time to receive a request body.
pub const DEFAULT_BODY_READ_TIMEOUT_SECS: u64 = 30;
/// Default idle time between requests on one connection.
pub const DEFAULT_CONNECTION_IDLE_TIMEOUT_SECS: u64 = 60;

#[derive(Clone, Copy, Debug)]
pub struct RequestLimits {
  pub body_bytes: usize,
  pub header_bytes: usize,
  pub request_line_bytes: usize,
  pub uri_bytes: usize,
  pub max_headers: usize,
  pub header_read_timeout: std::time::Duration,
  pub body_read_timeout: std::time::Duration,
  pub idle_timeout: std::time::Duration,
  pub request_timeout: std::time::Duration,
  pub keep_alive_timeout: std::time::Duration,
  pub max_requests: usize,
}

impl Default for RequestLimits {
  fn default() -> Self {
    Self {
      body_bytes: DEFAULT_BODY_LIMIT_BYTES,
      header_bytes: DEFAULT_HEADER_LIMIT_BYTES,
      request_line_bytes: DEFAULT_REQUEST_LINE_LIMIT_BYTES,
      uri_bytes: DEFAULT_URI_LIMIT_BYTES,
      max_headers: DEFAULT_MAX_HEADERS,
      header_read_timeout: std::time::Duration::from_secs(DEFAULT_HEADER_READ_TIMEOUT_SECS),
      body_read_timeout: std::time::Duration::from_secs(DEFAULT_BODY_READ_TIMEOUT_SECS),
      idle_timeout: std::time::Duration::from_millis(DEFAULT_IDLE_TIMEOUT_MS),
      request_timeout: std::time::Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
      keep_alive_timeout: std::time::Duration::from_secs(DEFAULT_KEEP_ALIVE_TIMEOUT_SECS),
      max_requests: DEFAULT_MAX_REQUESTS_PER_CONNECTION,
    }
  }
}

pub(crate) enum StreamRead {
  Ready(
    crate::core::request::Request,
    Option<crate::core::response::Response>,
  ),
  Idle,
  Closed,
  Error(crate::core::response::Response),
}

fn error_response(
  status: crate::core::status_code::StatusCode,
) -> crate::core::response::Response {
  crate::core::response::Response {
    status,
    headers: vec![],
    body: Vec::new().into(),
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyFraming {
  None,
  Length(usize),
  Chunked,
}

fn is_token_byte(byte: u8) -> bool {
  byte.is_ascii_alphanumeric()
    || matches!(byte, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
}

fn parse_header_line(line: &str) -> Result<(String, String), crate::core::status_code::StatusCode> {
  use crate::core::status_code::StatusCode;

  if line.starts_with(' ') || line.starts_with('\t') {
    return Err(StatusCode::BadRequest);
  }
  let Some((name, value)) = line.split_once(':') else {
    return Err(StatusCode::BadRequest);
  };
  if name.is_empty() || !name.bytes().all(is_token_byte) {
    return Err(StatusCode::BadRequest);
  }
  if value.bytes().any(|byte| (byte < 0x20 && byte != b'\t') || byte == 0x7f) {
    return Err(StatusCode::BadRequest);
  }
  Ok((name.to_string(), value.trim_matches(|character| character == ' ' || character == '\t').to_string()))
}

fn parse_request_headers(
  raw: &str,
  limits: &RequestLimits,
) -> Result<(Vec<(String, String)>, BodyFraming), crate::core::status_code::StatusCode> {
  use crate::core::status_code::StatusCode;

  let mut headers = Vec::new();
  let mut content_length: Option<usize> = None;
  let mut transfer_codings: Vec<String> = Vec::new();
  let mut transfer_encoding_seen = false;
  let mut host_count = 0usize;

  let mut lines = raw.split("\r\n");
  let request_line = lines.next().ok_or(StatusCode::BadRequest)?;
  if request_line.is_empty() || request_line.len() > limits.request_line_bytes {
    return Err(if request_line.len() > limits.request_line_bytes {
      StatusCode::UriTooLong
    } else {
      StatusCode::BadRequest
    });
  }
  let request_parts: Vec<&str> = request_line.split(' ').collect();
  if request_parts.len() != 3
    || request_parts.iter().any(|part| part.is_empty())
    || request_line.bytes().any(|byte| byte.is_ascii_control() || byte == b'\t')
    || !request_parts[0].bytes().all(is_token_byte)
  {
    return Err(StatusCode::BadRequest);
  }
  if request_parts[1].len() > limits.uri_bytes {
    return Err(StatusCode::UriTooLong);
  }
  if request_parts[1].contains('#') {
    return Err(StatusCode::BadRequest);
  }
  if request_parts[2] != "HTTP/1.1" {
    return Err(StatusCode::HttpVersionNotSupported);
  }

  for line in lines {
    if line.is_empty() {
      break;
    }
    if headers.len() >= limits.max_headers {
      return Err(StatusCode::RequestHeaderFieldsTooLarge);
    }
    let (name, value) = parse_header_line(line)?;
    headers.push((name.clone(), value.clone()));

    if name.eq_ignore_ascii_case("content-length") {
      if content_length.is_some() {
        return Err(StatusCode::BadRequest);
      }
      if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(StatusCode::BadRequest);
      }
      let length = value.parse::<usize>().map_err(|_| StatusCode::BadRequest)?;
      content_length = Some(length);
    } else if name.eq_ignore_ascii_case("transfer-encoding") {
      if transfer_encoding_seen {
        return Err(StatusCode::BadRequest);
      }
      transfer_encoding_seen = true;
      for coding in value.split(',') {
        let coding = coding.trim();
        if coding.is_empty() {
          return Err(StatusCode::BadRequest);
        }
        transfer_codings.push(coding.to_ascii_lowercase());
      }
    } else if name.eq_ignore_ascii_case("host") {
      host_count += 1;
      if value.is_empty()
        || value.contains(',')
        || value.bytes().any(|byte| byte.is_ascii_whitespace())
      {
        return Err(StatusCode::BadRequest);
      }
    }
  }

  if host_count != 1 {
    return Err(StatusCode::BadRequest);
  }

  if content_length.is_some() && !transfer_codings.is_empty() {
    return Err(StatusCode::BadRequest);
  }

  if !transfer_codings.is_empty() {
    if transfer_codings.len() != 1 || transfer_codings[0] != "chunked" {
      return Err(StatusCode::BadRequest);
    }
    return Ok((headers, BodyFraming::Chunked));
  }

  let framing = match content_length {
    Some(length) => BodyFraming::Length(length),
    None => BodyFraming::None,
  };
  Ok((headers, framing))
}

fn request_read_timeout(
  limits: &RequestLimits,
  started: Option<std::time::Instant>,
  body_started: Option<std::time::Instant>,
  keep_alive: bool,
) -> std::time::Duration {
  let Some(started_at) = started else {
    return if keep_alive {
      limits.idle_timeout.min(limits.keep_alive_timeout)
    } else {
      limits.idle_timeout
    };
  };

  let request_left = limits
    .request_timeout
    .checked_sub(started_at.elapsed())
    .unwrap_or_default();
  let (phase_started, phase_limit) = match body_started {
    Some(body_started) => (body_started, limits.body_read_timeout),
    None => (started_at, limits.header_read_timeout),
  };
  let phase_left = phase_limit
    .checked_sub(phase_started.elapsed())
    .unwrap_or_default();
  limits.idle_timeout.min(request_left.min(phase_left))
}

fn decode_percent_once(value: &str) -> Result<String, crate::core::status_code::StatusCode> {
  use crate::core::status_code::StatusCode;

  let bytes = value.as_bytes();
  let mut decoded = Vec::with_capacity(bytes.len());
  let mut index = 0;
  while index < bytes.len() {
    if bytes[index] != b'%' {
      decoded.push(bytes[index]);
      index += 1;
      continue;
    }
    if index + 2 >= bytes.len() {
      return Err(StatusCode::BadRequest);
    }
    let high = (bytes[index + 1] as char).to_digit(16).ok_or(StatusCode::BadRequest)? as u8;
    let low = (bytes[index + 2] as char).to_digit(16).ok_or(StatusCode::BadRequest)? as u8;
    decoded.push((high << 4) | low);
    index += 3;
  }
  String::from_utf8(decoded).map_err(|_| StatusCode::BadRequest)
}

fn find_crlf(bytes: &[u8]) -> Option<usize> {
  bytes.windows(2).position(|window| window == b"\r\n")
}

fn take_framed_request(
  buffer: &mut Vec<u8>,
  limits: &RequestLimits,
  idle_end: bool,
) -> Result<Option<Vec<u8>>, crate::core::status_code::StatusCode> {
  use crate::core::status_code::StatusCode;

  let Some(separator) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
    if let Some(request_line_end) = find_crlf(buffer) {
      if request_line_end > limits.request_line_bytes {
        return Err(StatusCode::UriTooLong);
      }
    } else if buffer.len() > limits.request_line_bytes {
      return Err(StatusCode::UriTooLong);
    }
    let completed_lines = buffer.windows(2).filter(|window| *window == b"\r\n").count();
    if completed_lines.saturating_sub(1) > limits.max_headers {
      return Err(StatusCode::RequestHeaderFieldsTooLarge);
    }
    if buffer.len() > limits.header_bytes {
      return Err(StatusCode::RequestHeaderFieldsTooLarge);
    }
    return Ok(None);
  };

  let head_end = separator + 4;
  if head_end > limits.header_bytes {
    return Err(StatusCode::RequestHeaderFieldsTooLarge);
  }

  let head = std::str::from_utf8(&buffer[..separator]).map_err(|_| StatusCode::BadRequest)?;
  let (_, framing) = parse_request_headers(head, limits)?;

  match framing {
    BodyFraming::None => {
      let method = head
        .split("\r\n")
        .next()
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or("");
      let unframed_body = matches!(method, "POST" | "PUT" | "DELETE" | "PATCH" | "QUERY");

      if unframed_body {
        let body_len = buffer.len().saturating_sub(head_end);
        if body_len > limits.body_bytes {
          return Err(StatusCode::PayloadTooLarge);
        }
        if !idle_end {
          return Ok(None);
        }
        return Ok(Some(buffer.drain(..).collect()));
      }

      Ok(Some(buffer.drain(..head_end).collect()))
    }
    BodyFraming::Length(length) => {
      if length > limits.body_bytes {
        return Err(StatusCode::PayloadTooLarge);
      }
      let end = head_end.checked_add(length).ok_or(StatusCode::PayloadTooLarge)?;
      if buffer.len() < end {
        return Ok(None);
      }
      Ok(Some(buffer.drain(..end).collect()))
    }
    BodyFraming::Chunked => {
      let mut cursor = head_end;
      let mut decoded = Vec::new();
      let mut metadata_bytes = 0usize;

      loop {
        let Some(line_len) = find_crlf(&buffer[cursor..]) else {
          if buffer.len().saturating_sub(cursor) > limits.header_bytes {
            return Err(StatusCode::RequestHeaderFieldsTooLarge);
          }
          return Ok(None);
        };

        metadata_bytes = metadata_bytes.saturating_add(line_len + 2);
        if metadata_bytes > limits.header_bytes {
          return Err(StatusCode::RequestHeaderFieldsTooLarge);
        }

        let line_end = cursor + line_len;
        let line = std::str::from_utf8(&buffer[cursor..line_end])
          .map_err(|_| StatusCode::BadRequest)?;
        let size_text = line.split(';').next().unwrap_or("").trim();
        if size_text.is_empty() {
          return Err(StatusCode::BadRequest);
        }
        let size_u64 = u64::from_str_radix(size_text, 16).map_err(|_| StatusCode::BadRequest)?;
        let size = usize::try_from(size_u64).map_err(|_| StatusCode::PayloadTooLarge)?;
        cursor = line_end + 2;

        if size == 0 {
          if buffer.len() < cursor + 2 {
            return Ok(None);
          }

          let consumed = if &buffer[cursor..cursor + 2] == b"\r\n" {
            cursor + 2
          } else {
            let Some(trailer_len) = buffer[cursor..]
              .windows(4)
              .position(|window| window == b"\r\n\r\n")
            else {
              if buffer.len().saturating_sub(cursor) > limits.header_bytes {
                return Err(StatusCode::RequestHeaderFieldsTooLarge);
              }
              return Ok(None);
            };

            if trailer_len + 4 > limits.header_bytes {
              return Err(StatusCode::RequestHeaderFieldsTooLarge);
            }

            let trailer = std::str::from_utf8(&buffer[cursor..cursor + trailer_len])
              .map_err(|_| StatusCode::BadRequest)?;
            let trailer_lines: Vec<&str> = trailer.split("\r\n").collect();
            if trailer_lines.len() > limits.max_headers {
              return Err(StatusCode::RequestHeaderFieldsTooLarge);
            }
            for line in trailer_lines {
              if line.is_empty() {
                continue;
              }
              let (name, _) = parse_header_line(line)?;
              if name.eq_ignore_ascii_case("content-length")
                || name.eq_ignore_ascii_case("transfer-encoding")
                || name.eq_ignore_ascii_case("host")
              {
                return Err(StatusCode::BadRequest);
              }
            }
            cursor + trailer_len + 4
          };

          let mut raw = buffer[..head_end].to_vec();
          raw.extend_from_slice(&decoded);
          buffer.drain(..consumed);
          return Ok(Some(raw));
        }

        if decoded.len().saturating_add(size) > limits.body_bytes {
          return Err(StatusCode::PayloadTooLarge);
        }

        let data_end = cursor.checked_add(size).ok_or(StatusCode::PayloadTooLarge)?;
        let chunk_end = data_end.checked_add(2).ok_or(StatusCode::PayloadTooLarge)?;
        if buffer.len() < chunk_end {
          return Ok(None);
        }
        if &buffer[data_end..chunk_end] != b"\r\n" {
          return Err(StatusCode::BadRequest);
        }

        decoded.extend_from_slice(&buffer[cursor..data_end]);
        cursor = chunk_end;
      }
    }
  }
}

/// Generates a persistent request reader for a specific async runtime.
macro_rules! create_async_parse_stream {
  (
    $(#[$outer:meta])*
    $func_name:ident,
    $stream_ty:ty,
    $buf_reader:ty,
    $async_read_ext:path,
    $async_buf_read_ext:path
  ) => {
    $(#[$outer])*
    pub(crate) async fn $func_name(
      stream: &mut $stream_ty,
      buffer: &mut Vec<u8>,
      routes: &std::collections::HashMap<(crate::core::request_type::Rt, String), crate::core::route::RouteEntry>,
      file_bases: &[String],
      limits: &crate::core::request::RequestLimits,
      keep_alive: bool,
    ) -> crate::core::request::StreamRead {
      use $async_read_ext;

      let mut started = if buffer.is_empty() {
        None
      } else {
        Some(std::time::Instant::now())
      };
      let mut body_started = None;

      loop {
        if started.is_none() && !buffer.is_empty() {
          started = Some(std::time::Instant::now());
        }
        if body_started.is_none() && buffer.windows(4).any(|window| window == b"\r\n\r\n") {
          body_started = Some(std::time::Instant::now());
        }

        match crate::core::request::take_framed_request(buffer, limits, false) {
          Ok(Some(raw)) => {
            let (request, early) =
              crate::core::request::Request::parse_raw_async(raw, routes, file_bases, limits).await;
            return crate::core::request::StreamRead::Ready(request, early);
          }
          Ok(None) => {}
          Err(status) => {
            return crate::core::request::StreamRead::Error(
              crate::core::request::error_response(status),
            );
          }
        }

        let wait = crate::core::request::request_read_timeout(
          limits,
          started,
          body_started,
          keep_alive,
        );

        if wait.is_zero() {
          return if started.is_some() {
            crate::core::request::StreamRead::Error(
              crate::core::request::error_response(
                crate::core::status_code::StatusCode::RequestTimeout,
              ),
            )
          } else {
            crate::core::request::StreamRead::Idle
          };
        }

        let mut chunk = [0u8; 4096];

        #[cfg(feature = "async_tokio")]
        let read = match tokio::time::timeout(wait, stream.read(&mut chunk)).await {
          Ok(result) => result,
          Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "request read timed out",
          )),
        };

        #[cfg(all(feature = "async_std", not(feature = "async_tokio")))]
        let read = match async_std::future::timeout(wait, stream.read(&mut chunk)).await {
          Ok(result) => result,
          Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "request read timed out",
          )),
        };

        #[cfg(all(feature = "async_smol", not(any(feature = "async_tokio", feature = "async_std"))))]
        let read = {
          use futures_lite::future;
          future::race(
            async { stream.read(&mut chunk).await.map(Some) },
            async {
              smol::Timer::after(wait).await;
              Ok(None)
            },
          )
          .await
          .and_then(|result| match result {
            Some(read) => Ok(read),
            None => Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "request read timed out")),
          })
        };

        match read {
          Ok(0) => {
            if buffer.is_empty() {
              return crate::core::request::StreamRead::Closed;
            }

            match crate::core::request::take_framed_request(buffer, limits, true) {
              Ok(Some(raw)) => {
                let (request, early) =
                  crate::core::request::Request::parse_raw_async(raw, routes, file_bases, limits).await;
                return crate::core::request::StreamRead::Ready(request, early);
              }
              Ok(None) => {
                return crate::core::request::StreamRead::Error(
                  crate::core::request::error_response(
                    crate::core::status_code::StatusCode::BadRequest,
                  ),
                );
              }
              Err(status) => {
                return crate::core::request::StreamRead::Error(
                  crate::core::request::error_response(status),
                );
              }
            }
          }
          Ok(n) => {
            if started.is_none() {
              started = Some(std::time::Instant::now());
            }
            buffer.extend_from_slice(&chunk[..n]);
          }
          Err(error)
            if error.kind() == std::io::ErrorKind::TimedOut
              || error.kind() == std::io::ErrorKind::WouldBlock =>
          {
            if started.is_none() {
              return crate::core::request::StreamRead::Idle;
            }

            match crate::core::request::take_framed_request(buffer, limits, true) {
              Ok(Some(raw)) => {
                let (request, early) =
                  crate::core::request::Request::parse_raw_async(raw, routes, file_bases, limits).await;
                return crate::core::request::StreamRead::Ready(request, early);
              }
              Ok(None) => {
                return crate::core::request::StreamRead::Error(
                  crate::core::request::error_response(
                    crate::core::status_code::StatusCode::RequestTimeout,
                  ),
                );
              }
              Err(status) => {
                return crate::core::request::StreamRead::Error(
                  crate::core::request::error_response(status),
                );
              }
            }
          }
          Err(_) => {
            return crate::core::request::StreamRead::Error(
              crate::core::request::error_response(
                crate::core::status_code::StatusCode::BadRequest,
              ),
            );
          }
        }
      }
    }
  };
}

#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
use crate::core::route::RouteEntry;
#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
use crate::core::request_type::{RequestType, Rt};
#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
use crate::core::response::Response;
#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
use crate::core::status_code::StatusCode;
#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
use std::collections::{BTreeMap, HashMap};
#[cfg(feature = "sync")]
use std::net::TcpStream;
#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
use std::path::Path;

#[cfg(feature = "async_std")]
use async_std;
#[cfg(feature = "async_smol")]
use futures_lite;
#[cfg(feature = "async_smol")]
use smol;
#[cfg(feature = "async_tokio")]
use tokio;

create_async_parse_stream!(
  #[cfg(feature = "async_tokio")]
  parse_stream_tokio,
  tokio::net::TcpStream,
  tokio::io::BufReader<_>,
  tokio::io::AsyncReadExt,
  tokio::io::AsyncBufReadExt
);

create_async_parse_stream!(
  #[cfg(feature = "async_std")]
  parse_stream_async_std,
  async_std::net::TcpStream,
  async_std::io::BufReader<_>,
  async_std::io::ReadExt,
  async_std::io::BufReadExt
);

create_async_parse_stream!(
  #[cfg(feature = "async_smol")]
  parse_stream_smol,
  smol::net::TcpStream,
  futures_lite::io::BufReader<_>,
  futures_lite::io::AsyncReadExt,
  futures_lite::io::AsyncBufReadExt
);

#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
pub struct Request {
  pub method: RequestType,
  pub path: String,
  pub version: String,
  pub headers: Vec<(String, String)>,
  pub body: Vec<u8>,
  pub params: HashMap<String, String>,
}

#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
impl Request {
  fn extract_params(route: &str, path: &str) -> HashMap<String, String> {
    let mut sorted: BTreeMap<String, String> = BTreeMap::new();
    let route_parts = route.split('/').collect::<Vec<_>>();
    let path_parts = path.split('/').collect::<Vec<_>>();
    if route_parts.len() != path_parts.len() {
      return HashMap::new();
    }
    for (i, part) in route_parts.iter().enumerate() {
      if part.starts_with('{') && part.ends_with('}') {
        let key = part.trim_matches(&['{', '}'][..]).to_string();
        sorted.insert(key, path_parts[i].to_string());
      } else if *part != path_parts[i] {
        return HashMap::new();
      }
    }
    sorted.into_iter().collect()
  }

  pub fn body_text(&self) -> Result<&str, std::str::Utf8Error> {
    std::str::from_utf8(&self.body)
  }

  pub fn origin(&self) -> Option<&str> {
    self
      .headers
      .iter()
      .find(|(k, _)| k.eq_ignore_ascii_case("origin"))
      .map(|(_, v)| v.as_str())
  }

  pub(crate) fn wants_close(&self) -> bool {
    self
      .headers
      .iter()
      .filter(|(key, _)| key.eq_ignore_ascii_case("connection"))
      .flat_map(|(_, value)| value.split(','))
      .any(|token| token.trim().eq_ignore_ascii_case("close"))
  }

  pub(crate) fn upgrade_handler(
    &self,
    routes: &HashMap<(Rt, String), RouteEntry>,
  ) -> Option<std::sync::Arc<dyn crate::core::upgrade::UpgradeHandler>> {
    if let Some(entry) = routes.get(&(self.method.clone(), self.path.clone())) {
      return entry.upgrade.clone();
    }

    for ((method, route_path), entry) in routes {
      if *method == self.method && !Self::extract_params(route_path, &self.path).is_empty() {
        return entry.upgrade.clone();
      }
    }

    None
  }

  #[cfg(feature = "sync")]
  pub(crate) fn parse_stream_sync(
    stream: &mut TcpStream,
    buffer: &mut Vec<u8>,
    routes: &HashMap<(Rt, String), RouteEntry>,
    file_bases: &[String],
    limits: &RequestLimits,
    keep_alive: bool,
  ) -> StreamRead {
    use std::io::Read;
    use std::time::Instant;

    let mut started = if buffer.is_empty() {
      None
    } else {
      Some(Instant::now())
    };
    let mut body_started = None;

    loop {
      if started.is_none() && !buffer.is_empty() {
        started = Some(Instant::now());
      }
      if body_started.is_none() && buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        body_started = Some(Instant::now());
      }

      match take_framed_request(buffer, limits, false) {
        Ok(Some(raw)) => {
          let (request, early) = Self::parse_raw_sync(raw, routes, file_bases, limits);
          let _ = stream.set_read_timeout(None);
          return StreamRead::Ready(request, early);
        }
        Ok(None) => {}
        Err(status) => {
          let _ = stream.set_read_timeout(None);
          return StreamRead::Error(error_response(status));
        }
      }

      let wait = request_read_timeout(limits, started, body_started, keep_alive);

      if wait.is_zero() {
        let _ = stream.set_read_timeout(None);
        return if started.is_some() {
          StreamRead::Error(error_response(StatusCode::RequestTimeout))
        } else {
          StreamRead::Idle
        };
      }

      let _ = stream.set_read_timeout(Some(wait));
      let mut chunk = [0u8; 4096];

      match stream.read(&mut chunk) {
        Ok(0) => {
          let _ = stream.set_read_timeout(None);
          if buffer.is_empty() {
            return StreamRead::Closed;
          }

          match take_framed_request(buffer, limits, true) {
            Ok(Some(raw)) => {
              let (request, early) = Self::parse_raw_sync(raw, routes, file_bases, limits);
              return StreamRead::Ready(request, early);
            }
            Ok(None) => return StreamRead::Error(error_response(StatusCode::BadRequest)),
            Err(status) => return StreamRead::Error(error_response(status)),
          }
        }
        Ok(n) => {
          if started.is_none() {
            started = Some(Instant::now());
          }
          buffer.extend_from_slice(&chunk[..n]);
        }
        Err(error)
          if error.kind() == std::io::ErrorKind::TimedOut
            || error.kind() == std::io::ErrorKind::WouldBlock =>
        {
          let _ = stream.set_read_timeout(None);
          if started.is_none() {
            return StreamRead::Idle;
          }

          match take_framed_request(buffer, limits, true) {
            Ok(Some(raw)) => {
              let (request, early) = Self::parse_raw_sync(raw, routes, file_bases, limits);
              return StreamRead::Ready(request, early);
            }
            Ok(None) => return StreamRead::Error(error_response(StatusCode::RequestTimeout)),
            Err(status) => return StreamRead::Error(error_response(status)),
          }
        }
        Err(_) => {
          let _ = stream.set_read_timeout(None);
          return StreamRead::Error(error_response(StatusCode::BadRequest));
        }
      }
    }
  }

  #[cfg(feature = "sync")]
  fn parse_raw_sync(
    raw: Vec<u8>,
    routes: &HashMap<(Rt, String), RouteEntry>,
    file_bases: &[String],
    limits: &RequestLimits,
  ) -> (Self, Option<Response>) {
    match Self::parse_raw_only(raw, routes, limits) {
      Ok(mut request) => {
        let early = request.route_sync(routes, file_bases);
        (request, early)
      }
      Err(response) => (Self::default(), Some(response)),
    }
  }

  #[cfg(any(feature = "async_tokio", feature = "async_std", feature = "async_smol"))]
  async fn parse_raw_async(
    raw: Vec<u8>,
    routes: &HashMap<(Rt, String), RouteEntry>,
    file_bases: &[String],
    limits: &RequestLimits,
  ) -> (Self, Option<Response>) {
    match Self::parse_raw_only(raw, routes, limits) {
      Ok(mut request) => {
        let early = request.route_async(routes, file_bases).await;
        (request, early)
      }
      Err(response) => (Self::default(), Some(response)),
    }
  }

  fn parse_raw_only(
    raw: Vec<u8>,
    routes: &HashMap<(Rt, String), RouteEntry>,
    limits: &RequestLimits,
  ) -> Result<Self, Response> {
    let separator = raw
      .windows(4)
      .position(|window| window == b"\r\n\r\n")
      .ok_or_else(|| Response {
        status: StatusCode::BadRequest,
        headers: vec![],
        body: Vec::new().into(),
      })?;

    let head = std::str::from_utf8(&raw[..separator]).map_err(|_| Response {
      status: StatusCode::BadRequest,
      headers: vec![],
      body: Vec::new().into(),
    })?;
    let body = raw[separator + 4..].to_vec();

    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or_else(|| Response {
      status: StatusCode::BadRequest,
      headers: vec![],
      body: Vec::new().into(),
    })?;
    let parts: Vec<&str> = request_line.split(' ').collect();
    if request_line.len() > limits.request_line_bytes
      || parts.len() != 3
      || parts.iter().any(|part| part.is_empty())
      || request_line.bytes().any(|byte| byte.is_ascii_control() || byte == b'\t')
    {
      return Err(Response {
        status: if request_line.len() > limits.request_line_bytes {
          StatusCode::UriTooLong
        } else {
          StatusCode::BadRequest
        },
        headers: vec![],
        body: Vec::new().into(),
      });
    }

    let method_str = parts[0];
    let path_str = parts[1];
    let version = parts[2];
    let allowed = [
      "GET", "POST", "PUT", "DELETE", "OPTIONS", "HEAD", "PATCH", "CONNECT", "TRACE", "QUERY",
    ];

    if !allowed.contains(&method_str) {
      return Err(Response {
        status: StatusCode::MethodNotAllowed,
        headers: vec![],
        body: Vec::new().into(),
      });
    }
    if version != "HTTP/1.1" {
      return Err(Response {
        status: StatusCode::HttpVersionNotSupported,
        headers: vec![],
        body: Vec::new().into(),
      });
    }

    if path_str.len() > limits.uri_bytes {
      return Err(Response {
        status: StatusCode::UriTooLong,
        headers: vec![],
        body: Vec::new().into(),
      });
    }
    if path_str.contains('#') {
      return Err(Response {
        status: StatusCode::BadRequest,
        headers: vec![],
        body: Vec::new().into(),
      });
    }

    let (headers, _) = parse_request_headers(head, limits).map_err(|status| Response {
      status,
      headers: vec![],
      body: Vec::new().into(),
    })?;

    let mut raw_path = path_str;
    let mut params = HashMap::new();
    let query = if let Some(position) = raw_path.find('?') {
      let query = decode_percent_once(&raw_path[position + 1..]).map_err(|status| Response {
        status,
        headers: vec![],
        body: Vec::new().into(),
      })?;
      raw_path = &raw_path[..position];
      Some(query)
    } else {
      None
    };
    let path = decode_percent_once(raw_path).map_err(|status| Response {
      status,
      headers: vec![],
      body: Vec::new().into(),
    })?;

    for (method, route_path) in routes.keys() {
      if *method == RequestType::from_str(method_str) {
        let path_params = Self::extract_params(route_path, &path);
        if !path_params.is_empty() {
          params.extend(path_params);
          break;
        }
      }
    }

    if let Some(query) = query {
      for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
          params.insert(key.to_string(), value.to_string());
        }
      }
    }

    Ok(Request {
      method: RequestType::from_str(method_str),
      path,
      version: version.to_string(),
      headers,
      body,
      params,
    })
  }

  #[cfg(feature = "sync")]
  pub fn route_sync(&mut self, routes: &HashMap<(Rt, String), RouteEntry>, file_bases: &[String]) -> Option<Response> {
    if let Some(entry) = routes.get(&(self.method.clone(), self.path.clone())) {
      return Some(futures::executor::block_on(entry.handler.handle(self)));
    }
    for ((m, rp), entry) in routes {
      if *m == self.method {
        let path_p = Self::extract_params(rp, &self.path);
        if !path_p.is_empty() {
          let mut merged = HashMap::new();
          for (k, v) in path_p {
            merged.insert(k, v);
          }
          for (k, v) in self.params.drain() {
            merged.insert(k, v);
          }
          self.params = merged;
          return Some(futures::executor::block_on(entry.handler.handle(self)));
        }
      }
    }
    if self.method == Rt::GET {
      return Some(self.serve_file(file_bases));
    }
    None
  }

  #[cfg(any(feature = "async_tokio", feature = "async_std", feature = "async_smol"))]
  pub async fn route_async(&mut self, routes: &HashMap<(Rt, String), RouteEntry>, file_bases: &[String]) -> Option<Response> {
    if let Some(entry) = routes.get(&(self.method.clone(), self.path.clone())) {
      return Some(entry.handler.handle(self).await);
    }
    for ((m, rp), entry) in routes {
      if *m == self.method {
        let path_p = Self::extract_params(rp, &self.path);
        if !path_p.is_empty() {
          let mut merged = HashMap::new();
          for (k, v) in path_p {
            merged.insert(k, v);
          }
          for (k, v) in self.params.drain() {
            merged.insert(k, v);
          }
          self.params = merged;
          return Some(entry.handler.handle(self).await);
        }
      }
    }
    if self.method == Rt::GET {
      return Some(self.serve_file(file_bases));
    }
    None
  }

  fn serve_file(&self, bases: &[String]) -> Response {
    for base in bases {
      let base_path = Path::new(base);
      if let Some(real_path) = crate::core::utils::secure_path(base_path, &self.path) {
        if let Ok(data) = std::fs::read(&real_path) {
          return Response {
            status: StatusCode::Ok,
            headers: vec![(
              "Content-Type".to_string(),
              crate::core::utils::get_content_type_quick(&real_path),
            )],
            body: data.into(),
          };
        }
      }
    }
    Response::new()
  }
}

#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
impl Default for Request {
  fn default() -> Self {
    Request {
      method: RequestType::GET,
      path: String::new(),
      version: String::new(),
      headers: vec![],
      body: Vec::new(),
      params: HashMap::new(),
    }
  }
}

#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
use std::fmt::{Display, Formatter};

#[cfg(any(
  feature = "sync",
  feature = "async_tokio",
  feature = "async_std",
  feature = "async_smol"
))]
impl Display for Request {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    let mut keys: Vec<&String> = self.params.keys().collect();
    keys.sort();
    let params_str = {
      let parts: Vec<String> = keys
        .into_iter()
        .map(|k| format!("\"{}\": \"{}\"", k, self.params[k]))
        .collect();
      format!("{{{}}}", parts.join(", "))
    };
    let body = String::from_utf8_lossy(&self.body);
    write!(
      f,
      "Method: {}\n\
       Path: {}\n\
       Version: {}\n\
       Headers: {:#?},\n\
       Body: {}\n\
       Params: {}",
      self.method, self.path, self.version, self.headers, body, params_str
    )
  }
}

#[cfg(feature = "sync")]
pub fn handle_request_sync(
  req: &mut Request,
  routes: &HashMap<(Rt, String), RouteEntry>,
  file_bases: &[String],
) -> Option<Response> {
  req.route_sync(routes, file_bases)
}

#[cfg(any(feature = "async_tokio", feature = "async_std", feature = "async_smol"))]
pub async fn handle_request_async(
  req: &mut Request,
  routes: &HashMap<(Rt, String), RouteEntry>,
  file_bases: &[String],
) -> Option<Response> {
  req.route_async(routes, file_bases).await
}

#[cfg(test)]
mod request_tests {
  use super::*;

  #[test]
  fn preserves_binary_request_body() {
    let mut raw = b"POST /binary HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\n".to_vec();
    raw.extend_from_slice(&[0x00, 0xff, 0x01, 0x02]);

    let request = Request::parse_raw_only(raw, &HashMap::new(), &RequestLimits::default()).expect("valid request");

    assert_eq!(request.body, vec![0x00, 0xff, 0x01, 0x02]);
    assert!(request.body_text().is_err());
  }

  #[test]
  fn rejects_ambiguous_body_framing() {
    let duplicate = "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n";
    assert_eq!(parse_request_headers(duplicate, &RequestLimits::default()).map(|(_, framing)| framing), Err(StatusCode::BadRequest));

    let mixed = "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n";
    assert_eq!(parse_request_headers(mixed, &RequestLimits::default()).map(|(_, framing)| framing), Err(StatusCode::BadRequest));
  }

  #[test]
  fn rejects_invalid_headers_and_host_cardinality() {
    let limits = RequestLimits::default();
    for raw in [
      "GET / HTTP/1.1\r\n\r\n",
      "GET / HTTP/1.1\r\nHost: one\r\nHost: two\r\n\r\n",
      "GET / HTTP/1.1\r\nHost: one\r\nInvalid Header: value\r\n\r\n",
      "GET / HTTP/1.1\r\nHost: one\r\n folded: value\r\n\r\n",
    ] {
      assert_eq!(parse_request_headers(raw, &limits), Err(StatusCode::BadRequest));
    }
  }

  #[test]
  fn preserves_duplicate_non_framing_headers() {
    let raw = "GET / HTTP/1.1\r\nHost: localhost\r\nX-Tag: one\r\nX-Tag: two\r\n\r\n";
    let (headers, framing) = parse_request_headers(raw, &RequestLimits::default()).expect("valid headers");

    assert_eq!(framing, BodyFraming::None);
    assert_eq!(headers.iter().filter(|(name, _)| name == "X-Tag").count(), 2);
  }

  #[test]
  fn enforces_configured_request_line_uri_and_header_count_limits() {
    let mut limits = RequestLimits::default();
    limits.request_line_bytes = 12;
    let mut buffer = b"GET /too-long HTTP/1.1\r\nHost: localhost\r\n\r\n".to_vec();
    assert_eq!(take_framed_request(&mut buffer, &limits, false), Err(StatusCode::UriTooLong));

    limits = RequestLimits::default();
    limits.uri_bytes = 4;
    let mut buffer = b"GET /long HTTP/1.1\r\nHost: localhost\r\n\r\n".to_vec();
    assert_eq!(take_framed_request(&mut buffer, &limits, false), Err(StatusCode::UriTooLong));

    limits = RequestLimits::default();
    limits.max_headers = 1;
    let mut buffer = b"GET / HTTP/1.1\r\nHost: localhost\r\nX-Test: yes\r\n\r\n".to_vec();
    assert_eq!(take_framed_request(&mut buffer, &limits, false), Err(StatusCode::RequestHeaderFieldsTooLarge));
  }

  #[test]
  fn decodes_path_and_query_once_and_rejects_bad_escapes() {
    assert_eq!(decode_percent_once("/a%20b/%252F").expect("valid escapes"), "/a b/%2F");
    assert_eq!(decode_percent_once("/bad%2").err(), Some(StatusCode::BadRequest));
    assert_eq!(decode_percent_once("/bad%GG").err(), Some(StatusCode::BadRequest));
  }

  #[test]
  fn configures_separate_read_deadlines_and_connection_idle_timeout() {
    let limits = RequestLimits::default();
    assert_eq!(limits.max_headers, 100);
    assert_eq!(limits.request_line_bytes, 10 * 1024);
    assert_eq!(limits.uri_bytes, 8 * 1024);
    assert_eq!(limits.header_read_timeout, std::time::Duration::from_secs(10));
    assert_eq!(limits.body_read_timeout, std::time::Duration::from_secs(30));
    assert_eq!(limits.idle_timeout, std::time::Duration::from_secs(60));

    let now = std::time::Instant::now();
    assert!(request_read_timeout(&limits, Some(now), None, false) <= limits.header_read_timeout);
    assert!(request_read_timeout(&limits, Some(now), Some(now), false) <= limits.body_read_timeout);
    assert_eq!(
      request_read_timeout(&limits, None, None, true),
      limits.keep_alive_timeout
    );
  }

  #[test]
  fn decodes_chunked_body_and_preserves_pipelined_request() {
    let mut buffer = b"POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\nGET /next HTTP/1.1\r\nHost: localhost\r\n\r\n".to_vec();
    let limits = RequestLimits::default();

    let raw = take_framed_request(&mut buffer, &limits, false)
      .expect("valid framing")
      .expect("complete request");
    let request = Request::parse_raw_only(raw, &HashMap::new(), &RequestLimits::default()).expect("valid request");

    assert_eq!(request.body, b"Wikipedia");
    assert_eq!(buffer, b"GET /next HTTP/1.1\r\nHost: localhost\r\n\r\n");
  }

  #[test]
  fn supports_chunk_extensions_and_trailers() {
    let mut buffer = b"POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n3;foo=bar\r\nabc\r\n0\r\nX-Test: yes\r\n\r\n".to_vec();
    let limits = RequestLimits::default();

    let raw = take_framed_request(&mut buffer, &limits, false)
      .expect("valid framing")
      .expect("complete request");
    let request = Request::parse_raw_only(raw, &HashMap::new(), &RequestLimits::default()).expect("valid request");

    assert_eq!(request.body, b"abc");
    assert!(buffer.is_empty());
  }

  #[test]
  fn rejects_unsupported_transfer_coding() {
    let raw = "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: gzip, chunked\r\n\r\n";
    assert_eq!(parse_request_headers(raw, &RequestLimits::default()).map(|(_, framing)| framing), Err(StatusCode::BadRequest));
  }

  #[test]
  fn enforces_chunked_body_limit() {
    let mut limits = RequestLimits::default();
    limits.body_bytes = 3;
    let mut buffer = b"POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n4\r\ntest\r\n0\r\n\r\n".to_vec();

    assert_eq!(
      take_framed_request(&mut buffer, &limits, false),
      Err(StatusCode::PayloadTooLarge)
    );
  }
}
