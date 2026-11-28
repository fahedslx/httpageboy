#![cfg(feature = "sync")]
mod support;
use qata::test_case;
use support::{POOL_SIZE, run_test, setup_test_server};
use httpageboy::{Request, Response, Rt, Server, StatusCode, route};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const REGULAR_SERVER_URL: &str = "127.0.0.1:38080";
const STRICT_SERVER_URL: &str = "127.0.0.1:38081";

fn common_server_definition(server_url: &str) -> Server {
  let mut server = Server::new(server_url, POOL_SIZE).expect("failed to bind test server");
  server.set_idle_timeout(std::time::Duration::from_millis(50));
  server.set_req_timeout(std::time::Duration::from_millis(100));
  server.routes([
    route!("/", Rt::GET, demo_handle_home),
    route!("/test", Rt::GET, demo_handle_get),
    route!("/test", Rt::POST, demo_handle_post),
    route!("/test/{param1}", Rt::POST, demo_handle_post),
    route!("/test/{param1}/{param2}", Rt::POST, demo_handle_post),
    route!("/test", Rt::PUT, demo_handle_put),
    route!("/test", Rt::PATCH, demo_handle_put),
    route!("/test", Rt::DELETE, demo_handle_delete),
    route!("/test", Rt::HEAD, demo_handle_head),
    route!("/test", Rt::OPTIONS, demo_handle_options),
    route!("/test", Rt::CONNECT, demo_handle_connect),
    route!("/test", Rt::TRACE, demo_handle_trace),
    route!("/query", Rt::QUERY, demo_handle_query),
    route!("/redirect", Rt::GET, demo_handle_redirect),
    route!("/json", Rt::GET, demo_handle_json),
    route!("/custom-header", Rt::GET, demo_handle_custom_header),
  ]);
  let res_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("res");
  server.add_files_source(res_path.to_str().unwrap());
  server
}

fn regular_server_definition() -> Server {
  common_server_definition(REGULAR_SERVER_URL)
}

fn strict_server_definition() -> Server {
  let mut server = common_server_definition(STRICT_SERVER_URL);
  server.set_request_line_limit(128);
  server.set_uri_limit(64);
  server.set_max_headers(3);
  server.set_header_read_timeout(std::time::Duration::from_secs(1));
  server.set_body_read_timeout(std::time::Duration::from_secs(1));
  server
}

fn boot_regular() {
  if let Err(err) = setup_test_server(Some(REGULAR_SERVER_URL), || regular_server_definition()) {
    panic!("{}", err);
  }
}

fn boot_strict() {
  if let Err(err) = setup_test_server(Some(STRICT_SERVER_URL), || strict_server_definition()) {
    panic!("{}", err);
  }
}

fn run_regular(request: &[u8], expected: &[u8]) -> String {
  match run_test(request, expected, Some(REGULAR_SERVER_URL)) {
    Ok(response) => response,
    Err(err) => panic!("{}", err),
  }
}

fn run_strict(request: &[u8], expected: &[u8]) -> String {
  match run_test(request, expected, Some(STRICT_SERVER_URL)) {
    Ok(response) => response,
    Err(err) => panic!("{}", err),
  }
}

fn demo_handle_home(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: "home".into(),
  }
}

fn demo_handle_post(_request: &Request) -> Response {
  // build a BTreeMap to get params in sorted key order
  let mut ordered: BTreeMap<&String, &String> = BTreeMap::new();
  for (k, v) in &_request.params {
    ordered.insert(k, v);
  }

  let request_string = format!(
    "Method: {}\nUri: {}\nParams: {:?}\nBody: {:?}",
    _request.method, _request.path, ordered, _request.body_text().unwrap_or("")
  );

  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: request_string.into(),
  }
}

fn demo_handle_get(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: "get".into(),
  }
}

fn demo_handle_put(_request: &Request) -> Response {
  let request_string = format!(
    "Method: {}\nUri: {}\nParams: {:?}\nBody: {:?}",
    _request.method, _request.path, _request.params, _request.body_text().unwrap_or("")
  );
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: request_string.into(),
  }
}

fn demo_handle_delete(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: "delete".into(),
  }
}

fn demo_handle_head(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: "head".into(),
  }
}

fn demo_handle_options(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: "options".into(),
  }
}

fn demo_handle_connect(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: "connect".into(),
  }
}

fn demo_handle_trace(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: "trace".into(),
  }
}

fn demo_handle_query(request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![],
    body: format!("query:{}", request.body_text().unwrap_or("")).into(),
  }
}

fn demo_handle_redirect(_request: &Request) -> Response {
  Response {
    status: StatusCode::TemporaryRedirect,
    headers: vec![
      ("Location".to_string(), "https://example.com".to_string()),
      ("Content-Type".to_string(), "text/plain".to_string()),
    ],
    body: Vec::new().into(),
  }
}

fn demo_handle_json(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![("Content-Type".to_string(), "application/json".to_string())],
    body: br#"{"ok":true}"#.into(),
  }
}

fn demo_handle_custom_header(_request: &Request) -> Response {
  Response {
    status: StatusCode::Ok,
    headers: vec![
      ("Content-Type".to_string(), "text/plain".to_string()),
      ("X-Trace-Id".to_string(), "abc-123".to_string()),
    ],
    body: b"custom".into(),
  }
}

test_case! {
  #[test]
  test test_home {
    boot_regular();
    let request = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"home";
    run_regular(request, expected_response);
  }

  #[test]
  test test_get {
    boot_regular();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"get";
    run_regular(request, expected_response);
  }

  #[test]
  test test_persistent_connection_handles_multiple_requests {
    boot_regular();
    let mut stream = TcpStream::connect(REGULAR_SERVER_URL).expect("connect to test server");
    stream
      .write_all(
        b"GET /test HTTP/1.1\r\nHost: localhost\r\n\r\nGET /test HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
      )
      .expect("write requests");

    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read responses");

    assert_eq!(response.matches("HTTP/1.1 200 OK").count(), 2, "{response}");
    assert_eq!(response.matches("\r\n\r\nget").count(), 2, "{response}");
  }

  #[test]
  test test_chunked_request_body {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
    let expected_response = b"Body: \"Wikipedia\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_get_with_query {
    boot_regular();
    let request = b"GET /test?foo=bar&baz=qux HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"get";
    run_regular(request, expected_response);
  }

  #[test]
  test test_get_no_content_length {
    boot_regular();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"get";
    run_regular(request, expected_response);
  }

  #[test]
  test test_get_with_content_length_matching_body {
    boot_regular();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\nping";
    let expected_response = b"get";
    run_regular(request, expected_response);
  }

  #[test]
  test test_get_with_content_length_smaller_than_body {
    boot_regular();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\n\r\npong";
    let expected_response = b"get";
    run_regular(request, expected_response);
  }

  #[test]
  test test_get_with_content_length_larger_than_body {
    boot_regular();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 10\r\n\r\nhi";
    let expected_response = b"HTTP/1.1 400 Bad Request";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\n\r\nmueve tu cuerpo";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"mueve tu cuerpo\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_without_content_length_client_keeps_socket_open {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\n\r\npayload-open";
    let mut stream = TcpStream::connect(REGULAR_SERVER_URL).expect("connect to test server");
    stream.write_all(request).expect("write request");
    stream
      .set_read_timeout(Some(Duration::from_millis(500)))
      .expect("set read timeout");
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
      match stream.read(&mut chunk) {
        Ok(0) => break,
        Ok(n) => buf.extend_from_slice(&chunk[..n]),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => break,
        Err(e) => panic!("read error: {:?}", e),
      }
    }
    let text = String::from_utf8_lossy(&buf);
    assert!(
      text.contains("HTTP/1.1 200 OK") && text.contains("Body: \"payload-open\""),
      "response not received or missing body, got: {}",
      text
    );
  }

  #[test]
  test test_post_without_content_length_empty_body {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_with_query {
    boot_regular();
    let request = b"POST /test?foo=bar HTTP/1.1\r\nHost: localhost\r\n\r\nmueve tu cuerpo";
    let expected_response = b"Method: POST\nUri: /test\nParams: {\"foo\": \"bar\"}\nBody: \"mueve tu cuerpo\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_with_content_length {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 15\r\n\r\nmueve tu cuerpo";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"mueve tu cuerpo\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_with_params {
    boot_regular();
    let request = b"POST /test/hola/que?param4=hoy&param3=hace HTTP/1.1\r\nHost: localhost\r\n\r\nmueve tu cuerpo";
    let expected_response =
      b"Method: POST\nUri: /test/hola/que\nParams: {\"param1\": \"hola\", \"param2\": \"que\", \"param3\": \"hace\", \"param4\": \"hoy\"}\nBody: \"mueve tu cuerpo\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_with_incomplete_path_params {
    boot_regular();
    let request = b"POST /test/hola HTTP/1.1\r\nHost: localhost\r\n\r\nmueve tu cuerpo";
    let expected_response = b"Method: POST\nUri: /test/hola\nParams: {\"param1\": \"hola\"}\nBody: \"mueve tu cuerpo\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_without_content_length_body {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\n\r\nbody";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"body\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_with_matching_content_length {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\nbody";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"body\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_with_smaller_content_length {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\nbody";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"bo\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_post_with_larger_content_length {
    boot_regular();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 10\r\n\r\nbody";
    let expected_response = b"HTTP/1.1 400 Bad Request";
    run_regular(request, expected_response);
  }

  #[test]
  test test_put {
    boot_regular();
    let request = b"PUT /test HTTP/1.1\r\nHost: localhost\r\n\r\nmueve tu cuerpo";
    let expected_response = b"Method: PUT\nUri: /test\nParams: {}\nBody: \"mueve tu cuerpo\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_put_without_content_length {
    boot_regular();
    let request = b"PUT /test HTTP/1.1\r\nHost: localhost\r\n\r\nput";
    let expected_response = b"Method: PUT\nUri: /test\nParams: {}\nBody: \"put\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_put_with_matching_content_length {
    boot_regular();
    let request = b"PUT /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 3\r\n\r\nput";
    let expected_response = b"Method: PUT\nUri: /test\nParams: {}\nBody: \"put\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_put_with_smaller_content_length {
    boot_regular();
    let request = b"PUT /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\n\r\nput";
    let expected_response = b"Method: PUT\nUri: /test\nParams: {}\nBody: \"p\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_put_with_larger_content_length {
    boot_regular();
    let request = b"PUT /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 8\r\n\r\nput";
    let expected_response = b"HTTP/1.1 400 Bad Request";
    run_regular(request, expected_response);
  }

  #[test]
  test test_patch {
    boot_regular();
    let request = b"PATCH /test HTTP/1.1\r\nHost: localhost\r\n\r\npatch";
    let expected_response = b"Method: PATCH\nUri: /test\nParams: {}\nBody: \"patch\"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_head {
    boot_regular();
    let request = b"HEAD /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let response = run_regular(request, b"HTTP/1.1 200 OK");
    assert!(!response.ends_with("\r\n\r\nhead"), "{response}");
  }

  #[test]
  test test_options {
    boot_regular();
    let request = b"OPTIONS /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"options";
    run_regular(request, expected_response);
  }

  #[test]
  test test_connect {
    boot_regular();
    let request = b"CONNECT /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"connect";
    run_regular(request, expected_response);
  }

  #[test]
  test test_trace {
    boot_regular();
    let request = b"TRACE /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"trace";
    run_regular(request, expected_response);
  }

  #[test]
  test test_query_with_body {
    boot_regular();
    let request = b"QUERY /query HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello";
    let expected_response = b"query:hello";
    run_regular(request, expected_response);
  }

  #[test]
  test test_query_without_content_length {
    boot_regular();
    let request = b"QUERY /query HTTP/1.1\r\nHost: localhost\r\n\r\nhello";
    let expected_response = b"query:hello";
    run_regular(request, expected_response);
  }

  #[test]
  test test_delete {
    boot_regular();
    let request = b"DELETE /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"delete";
    run_regular(request, expected_response);
  }

  #[test]
  test test_delete_no_content_length {
    boot_regular();
    let request = b"DELETE /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"delete";
    run_regular(request, expected_response);
  }

  #[test]
  test test_delete_with_content_length_matching_body {
    boot_regular();
    let request = b"DELETE /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\nping";
    let expected_response = b"delete";
    run_regular(request, expected_response);
  }

  #[test]
  test test_delete_with_content_length_smaller_than_body {
    boot_regular();
    let request = b"DELETE /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\n\r\nping";
    let expected_response = b"delete";
    run_regular(request, expected_response);
  }

  #[test]
  test test_delete_with_content_length_larger_than_body {
    boot_regular();
    let request = b"DELETE /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 20\r\n\r\nping";
    let expected_response = b"HTTP/1.1 400 Bad Request";
    run_regular(request, expected_response);
  }

  #[test]
  test test_strict_mode_without_content_length {
    boot_strict();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\n\r\npayload";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"payload\"";
    run_strict(request, expected_response);
  }

  #[test]
  test test_strict_mode_with_content_length {
    boot_strict();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 7\r\n\r\npayload";
    let expected_response = b"Method: POST\nUri: /test\nParams: {}\nBody: \"payload\"";
    run_strict(request, expected_response);
  }

  #[test]
  test test_strict_mode_get_without_content_length {
    boot_strict();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"get";
    run_strict(request, expected_response);
  }

  #[test]
  test test_file_exists {
    boot_regular();
    let request = b"GET /numano.png HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"HTTP/1.1 200 OK";
    run_regular(request, expected_response);
  }

  #[test]
  test test_file_not_found {
    boot_regular();
    let request = b"GET /test.png HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"HTTP/1.1 404 Not Found";
    run_regular(request, expected_response);
  }

  #[test]
  test test_method_not_allowed {
    boot_regular();
    let request = b"BREW /coffee HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"HTTP/1.1 405 Method Not Allowed";
    run_regular(request, expected_response);
  }

  #[test]
  test test_allowed_method_missing_route {
    boot_regular();
    let request = b"TRACE /missing HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"HTTP/1.1 404 Not Found";
    run_regular(request, expected_response);
  }

  #[test]
  test test_empty_request {
    boot_regular();
    let request = b"";
    let expected_response = b"";
    run_regular(request, expected_response);
  }

  #[test]
  test test_malformed_request {
    boot_regular();
    let request = b"THIS_IS_NOT_HTTP\r\n\r\n";
    let expected_response = b"HTTP/1.1 400 Bad Request";
    run_regular(request, expected_response);
  }

  #[test]
  test test_unsupported_http_version {
    boot_regular();
    let request = b"GET / HTTP/0.9\r\n\r\n";
    let expected_response = b"HTTP/1.1 505 HTTP Version Not Supported";
    run_regular(request, expected_response);
  }

  #[test]
  test test_long_path {
    boot_regular();
    let long_path = "/".to_string() + &"a".repeat(10_000);
    let request = format!("GET {} HTTP/1.1\r\nHost: localhost\r\n\r\n", long_path);
    let expected_response = b"HTTP/1.1 414 URI Too Long";
    run_regular(request.as_bytes(), expected_response);
  }

  #[test]
  test test_missing_method {
    boot_regular();
    let request = b"/ HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let expected_response = b"HTTP/1.1 400 Bad Request";
    run_regular(request, expected_response);
  }

  #[test]
  test test_redirect_with_location_header {
    boot_regular();
    let response = run_regular(b"GET /redirect HTTP/1.1\r\nHost: localhost\r\n\r\n", b"HTTP/1.1 307 Temporary Redirect");
    assert!(
      response.contains("Location: https://example.com"),
      "missing Location header: {}",
      response
    );
    assert!(
      response.contains("Content-Length: 0"),
      "wrong Content-Length for redirect: {}",
      response
    );
  }

  #[test]
  test test_json_content_type_header {
    boot_regular();
    let response = run_regular(b"GET /json HTTP/1.1\r\nHost: localhost\r\n\r\n", br#"{"ok":true}"#);
    assert!(
      response.contains("Content-Type: application/json"),
      "missing JSON content type: {}",
      response
    );
    assert!(
      response.contains("Content-Length: 11"),
      "wrong Content-Length for JSON: {}",
      response
    );
  }

  #[test]
  test test_custom_header_is_serialized {
    boot_regular();
    let response = run_regular(b"GET /custom-header HTTP/1.1\r\nHost: localhost\r\n\r\n", b"custom");
    assert!(
      response.contains("X-Trace-Id: abc-123"),
      "missing custom header: {}",
      response
    );
    assert!(
      response.contains("Content-Type: text/plain"),
      "missing Content-Type: {}",
      response
    );
  }

  #[test]
  test test_rejects_missing_host {
    boot_strict();
    let request = b"GET /test HTTP/1.1\r\n\r\n";
    run_strict(request, b"HTTP/1.1 400 Bad Request");
  }

  #[test]
  test test_rejects_malformed_header {
    boot_strict();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\nBad Header: value\r\n\r\n";
    run_strict(request, b"HTTP/1.1 400 Bad Request");
  }

  #[test]
  test test_rejects_duplicate_content_length {
    boot_strict();
    let request = b"POST /test HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n";
    run_strict(request, b"HTTP/1.1 400 Bad Request");
  }

  #[test]
  test test_enforces_configured_header_count {
    boot_strict();
    let request = b"GET /test HTTP/1.1\r\nHost: localhost\r\nX-A: a\r\nX-B: b\r\nX-C: c\r\n\r\n";
    run_strict(request, b"HTTP/1.1 431 Request Header Fields Too Large");
  }

  #[test]
  test test_enforces_configured_uri_limit {
    boot_strict();
    let long_path = "/".to_string() + &"a".repeat(65);
    let request = format!("GET {} HTTP/1.1\r\nHost: localhost\r\n\r\n", long_path);
    run_strict(request.as_bytes(), b"HTTP/1.1 414 URI Too Long");
  }



}
