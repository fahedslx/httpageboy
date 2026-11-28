#![cfg(feature = "sync")]

use crate::core::cors::CorsPolicy;
use crate::core::request::{Request, RequestLimits, StreamRead, handle_request_sync};
use crate::core::request_type::Rt;
use crate::core::route::{Route, RouteEntry};
use crate::core::response::Response;
use crate::runtime::shared::{
  INTERNAL_SERVER_ERROR_HEAD, file_source_path, print_server_info, response_head, response_or_default,
};
use crate::runtime::sync::threadpool::ThreadPool;
use std::collections::HashMap;
use std::io::prelude::Write;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

pub struct Server {
  url: String,
  listener: TcpListener,
  pool: Arc<Mutex<ThreadPool>>,
  routes: HashMap<(Rt, String), RouteEntry>,
  files_sources: Vec<String>,
  cors: Option<Arc<CorsPolicy>>,
  limits: RequestLimits,
}

impl Server {
  pub fn new(serving_url: &str, pool_size: u8) -> Result<Server, std::io::Error> {
    let listener = TcpListener::bind(serving_url)?;
    let url = listener.local_addr()?.to_string();
    let pool = Arc::new(Mutex::new(ThreadPool::new(pool_size as usize)));

    Ok(Server {
      url,
      listener,
      pool,
      routes: HashMap::new(),
      files_sources: Vec::new(),
      cors: Some(Arc::new(CorsPolicy::default())),
      limits: RequestLimits::default(),
    })
  }

  pub fn set_body_limit(&mut self, bytes: usize) {
    self.limits.body_bytes = bytes;
  }

  pub fn set_header_limit(&mut self, bytes: usize) {
    self.limits.header_bytes = bytes;
  }

  pub fn set_request_line_limit(&mut self, bytes: usize) {
    self.limits.request_line_bytes = bytes;
  }

  pub fn set_uri_limit(&mut self, bytes: usize) {
    self.limits.uri_bytes = bytes;
  }

  pub fn set_max_headers(&mut self, count: usize) {
    self.limits.max_headers = count;
  }

  pub fn set_header_read_timeout(&mut self, timeout: Duration) {
    self.limits.header_read_timeout = timeout;
  }

  pub fn set_body_read_timeout(&mut self, timeout: Duration) {
    self.limits.body_read_timeout = timeout;
  }

  pub fn set_idle_timeout(&mut self, timeout: Duration) {
    self.limits.idle_timeout = timeout;
  }

  pub fn set_req_timeout(&mut self, timeout: Duration) {
    self.limits.request_timeout = timeout;
  }

  pub fn set_keep_alive(&mut self, timeout: Duration) {
    self.limits.keep_alive_timeout = timeout;
  }

  pub fn set_max_requests(&mut self, requests: usize) {
    self.limits.max_requests = requests.max(1);
  }

  pub fn set_cors(&mut self, policy: CorsPolicy) {
    self.cors = Some(Arc::new(policy));
  }

  pub fn set_cors_str(&mut self, config: &str) {
    self.set_cors(CorsPolicy::from_config_str(config));
  }

  pub fn url(&self) -> &str {
    self.url.as_str()
  }

  pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
    self.listener.local_addr()
  }

  pub fn routes<I>(&mut self, routes: I)
  where
    I: IntoIterator<Item = Route>,
  {
    for route in routes {
      let (key, handler) = route.into_parts();
      self.routes.insert(key, handler);
    }
  }

  pub fn add_files_source<S>(&mut self, base: S)
  where
    S: Into<String>,
  {
    self.files_sources.push(file_source_path(base));
  }

  pub fn run(&self) {
    print_server_info(self.listener.local_addr().unwrap());
    for stream in self.listener.incoming() {
      match stream {
        Ok(stream) => {
          self.handle_stream(stream);
        }
        Err(_err) => {
          // could log error here
        }
      }
    }
  }

  pub fn run_until_shutdown(&self, shutdown_rx: mpsc::Receiver<()>) {
    print_server_info(self.listener.local_addr().unwrap());
    let _ = self.listener.set_nonblocking(true);
    loop {
      if shutdown_rx.try_recv().is_ok() {
        break;
      }
      match self.listener.accept() {
        Ok((stream, _)) => self.handle_stream(stream),
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
          std::thread::sleep(Duration::from_millis(10));
        }
        Err(_err) => {}
      }
    }
    self.stop();
  }

  pub fn stop(&self) {
    let mut pool = self.pool.lock().unwrap();
    pool.stop();
  }

  fn handle_stream(&self, stream: TcpStream) {
    let routes_local = self.routes.clone();
    let sources_local = self.files_sources.clone();
    let cors_policy = self.cors.clone();
    let limits = self.limits;
    let pool = Arc::clone(&self.pool);

    pool.lock().unwrap().run(move || {
      let mut stream = stream;
      let mut buffer = Vec::new();
      let mut handled = 0usize;

      loop {
        let (mut request, early_resp) = match Request::parse_stream_sync(
          &mut stream,
          &mut buffer,
          &routes_local,
          &sources_local,
          &limits,
          handled > 0,
        ) {
          StreamRead::Ready(request, early) => (request, early),
          StreamRead::Idle | StreamRead::Closed => break,
          StreamRead::Error(response) => {
            let _ = Self::send_response(
              &mut stream,
              &response,
              None,
              true,
              cors_policy.as_deref(),
              None,
            );
            break;
          }
        };

        handled += 1;
        let origin = request.origin().map(str::to_string);
        let method = request.method.clone();
        let upgrade = request.upgrade_handler(&routes_local);
        let request_close = request.wants_close();

        let response = if let Some(resp) = early_resp {
          resp
        } else {
          let routed = handle_request_sync(&mut request, &routes_local, &sources_local);
          response_or_default(routed, &method, cors_policy.as_deref())
        };

        if response.status == crate::StatusCode::SwitchingProtocols {
          if let Some(upgrade) = upgrade {
            if !Self::send_response(
              &mut stream,
              &response,
              Some(&method),
              false,
              cors_policy.as_deref(),
              origin.as_deref(),
            ) {
              return;
            }
            futures::executor::block_on(upgrade.handle(request, stream));
            return;
          }
        }

        let response_close = response
          .headers
          .iter()
          .filter(|(key, _)| key.eq_ignore_ascii_case("connection"))
          .flat_map(|(_, value)| value.split(','))
          .any(|token| token.trim().eq_ignore_ascii_case("close"));
        let close = request_close || response_close || handled >= limits.max_requests;

        if !Self::send_response(
          &mut stream,
          &response,
          Some(&method),
          close,
          cors_policy.as_deref(),
          origin.as_deref(),
        ) {
          break;
        }

        if close {
          break;
        }
      }
    });
  }

  fn send_response(
    stream: &mut TcpStream,
    response: &Response,
    method: Option<&Rt>,
    close: bool,
    cors: Option<&CorsPolicy>,
    origin: Option<&str>,
  ) -> bool {
    let Some(header) = response_head(response, method, close, cors, origin) else {
      let _ = stream.write_all(INTERNAL_SERVER_ERROR_HEAD.as_bytes());
      let _ = stream.flush();
      let _ = stream.shutdown(Shutdown::Both);
      return false;
    };

    let _ = stream.write_all(header.as_bytes());
    if crate::runtime::shared::response_has_content(method, response) {
      let _ = stream.write_all(response.body.as_ref());
    }
    let _ = stream.flush();
    if close {
      let _ = stream.shutdown(Shutdown::Both);
    }
    true
  }
}
