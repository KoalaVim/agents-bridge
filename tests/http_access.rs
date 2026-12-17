//! HTTP transport: access checks and routing (SPEC.md 7.3, 7.4).

mod common;
use common::*;

const GOOD_ID: &str = "client=abc";

fn no_cors(r: &HttpResponse) {
    for (k, _) in &r.headers {
        assert!(
            !k.to_ascii_lowercase().starts_with("access-control-"),
            "unexpected CORS header {k}"
        );
    }
}

fn host(s: &Server) -> String {
    format!("127.0.0.1:{}", s.port())
}

fn bearer(s: &Server) -> String {
    format!("Bearer {}", s.token())
}

#[tokio::test]
async fn unknown_path_with_valid_credentials_is_404() {
    let s = Server::start();
    for (m, p) in [
        ("GET", "/x"),
        ("GET", "/"),
        ("GET", "/v1/rpc?client=abc"),
        ("POST", "/v1/stream?client=abc"),
    ] {
        let r = s.http(m, p, None).await;
        assert_eq!(r.status, 404, "{m} {p}");
        assert!(r.header("content-type").unwrap().starts_with("text/plain"));
        no_cors(&r);
    }
}

#[tokio::test]
async fn forged_host_is_403() {
    let s = Server::start();
    let auth = bearer(&s);
    let evil = format!("evil.example:{}", s.port());
    let wrong_port = format!("127.0.0.1:{}", s.port().wrapping_add(1));
    let path = format!("/v1/stream?{GOOD_ID}");
    for h in [evil.as_str(), wrong_port.as_str(), "127.0.0.1", "localhost"] {
        let r = s
            .http_with("GET", &path, &[("Host", h), ("Authorization", &auth)], None)
            .await;
        assert_eq!(r.status, 403, "Host {h}");
        no_cors(&r);
    }
    let r = s
        .http_with("GET", &path, &[("Authorization", &auth)], None)
        .await;
    assert_eq!(r.status, 403, "missing Host");
    no_cors(&r);
}

#[tokio::test]
async fn origin_header_is_403() {
    let s = Server::start();
    let (h, a) = (host(&s), bearer(&s));
    let r = s
        .http_with(
            "GET",
            "/v1/stream?client=abc",
            &[
                ("Host", &h),
                ("Authorization", &a),
                ("Origin", "http://localhost:3000"),
            ],
            None,
        )
        .await;
    assert_eq!(r.status, 403);
    no_cors(&r);
}

#[tokio::test]
async fn missing_or_wrong_token_is_401_and_creates_no_session() {
    let tmp = tempfile::tempdir().unwrap();
    let run = start_in_process(tmp.path()).await;
    let host = format!("127.0.0.1:{}", run.port);
    let path = "/v1/stream?client=abc";
    let bad = format!("Bearer {}x", run.token);
    let short = format!("Bearer {}", &run.token[..run.token.len() - 1]);
    let tries: Vec<Vec<(&str, &str)>> = vec![
        vec![("Host", &host)],
        vec![("Host", &host), ("Authorization", &bad)],
        vec![("Host", &host), ("Authorization", &short)],
        vec![("Host", &host), ("Authorization", &run.token)],
        vec![("Host", &host), ("Authorization", "Basic abc")],
    ];
    for hs in tries {
        let mut req = format!("GET {path} HTTP/1.1\r\n");
        for (k, v) in &hs {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        let r = http_raw(run.port, req.as_bytes()).await;
        assert_eq!(r.status, 401, "{hs:?}");
        no_cors(&r);
    }
    assert!(run.bridge.lock().sessions.is_empty());
    run.bridge.request_shutdown("test");
    let _ = run.join.await;
}

#[tokio::test]
async fn bad_client_id_is_400() {
    let s = Server::start();
    let long = format!("/v1/stream?client={}", "a".repeat(129));
    for p in [
        "/v1/stream?client=a%20b",
        "/v1/stream?client=a+b",
        "/v1/stream?client=a b",
        "/v1/stream?client=",
        "/v1/stream",
        "/v1/stream?other=abc",
        "/v1/stream?client=a%2",
        long.as_str(),
    ] {
        // A raw space would break the request line; skip it over the wire.
        if p.contains(' ') {
            continue;
        }
        let r = s.http("GET", p, None).await;
        assert_eq!(r.status, 400, "{p}");
        no_cors(&r);
    }
    let r = s.http("POST", "/v1/rpc?client=a%20b", Some(b"{}")).await;
    assert_eq!(r.status, 400);
    let r = s.http("POST", "/v1/rpc", Some(b"{}")).await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn bad_client_id_via_stream_helper_reports_400() {
    let s = Server::start();
    let st = s.stream("a%20b").await;
    assert_eq!(st.status, 400);
    assert!(st.header("content-type").unwrap().starts_with("text/plain"));
}

#[tokio::test]
async fn options_preflight_is_404_without_cors_headers() {
    let s = Server::start();
    let r = s.http("OPTIONS", "/v1/rpc?client=abc", None).await;
    assert_eq!(r.status, 404);
    no_cors(&r);
    let h = host(&s);
    let r = s
        .http_with(
            "OPTIONS",
            "/v1/rpc?client=abc",
            &[
                ("Host", &h),
                ("Origin", "http://localhost:3000"),
                ("Access-Control-Request-Method", "POST"),
            ],
            None,
        )
        .await;
    assert_eq!(r.status, 403);
    no_cors(&r);
    // Without credentials the preflight still has no CORS headers.
    let r = s
        .http_with("OPTIONS", "/v1/rpc?client=abc", &[("Host", &h)], None)
        .await;
    assert_eq!(r.status, 401);
    no_cors(&r);
}

#[tokio::test]
async fn localhost_host_is_accepted() {
    let s = Server::start();
    let a = bearer(&s);
    for name in ["localhost", "LocalHost"] {
        let h = format!("{name}:{}", s.port());
        let r = s
            .http_with(
                "GET",
                "/v1/stream?client=a%20b",
                &[("Host", &h), ("Authorization", &a)],
                None,
            )
            .await;
        assert_eq!(r.status, 400, "Host {h}");
    }
}

#[tokio::test]
async fn jsonl_still_works_alongside_http() {
    let s = Server::start();
    let _c = s.client("ui", "x").await;
    let r = s.http("GET", "/x", None).await;
    assert_eq!(r.status, 404);
}
