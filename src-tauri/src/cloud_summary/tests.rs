use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

const SYNTHETIC_KEY: &str = "synthetic-test-key-not-a-secret";
const OPEN_OK: &str =
    r#"{"choices":[{"finish_reason":"stop","message":{"content":"{\"ok\":true}"}}]}"#;
const ANTHROPIC_OK: &str = r#"{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"meeting_summary","input":{"ok":true}}]}"#;

pub(crate) struct Reply {
    status: u16,
    body: &'static str,
    headers: &'static str,
    delay: Duration,
}

pub(crate) fn reply(status: u16, body: &'static str) -> Reply {
    Reply {
        status,
        body,
        headers: "",
        delay: Duration::ZERO,
    }
}

pub(crate) struct Request {
    headers: String,
    pub(crate) body: Value,
}

fn read_request(stream: &mut TcpStream) -> Request {
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    stream.set_nonblocking(false).unwrap();
    let mut read = BufReader::new(stream);
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        let bytes = read.read_line(&mut line).unwrap();
        assert!(bytes > 0);
        headers.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let lower = headers.to_ascii_lowercase();
    // A GET carries no body and no content-length.
    let length: usize = lower
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |n| n.trim().parse().unwrap());
    let mut bytes = vec![0; length];
    read.read_exact(&mut bytes).unwrap();
    Request {
        headers: lower,
        body: if length == 0 {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        },
    }
}

fn fake(
    provider: Provider,
    replies: Vec<Reply>,
    timeout: Duration,
) -> (Session, thread::JoinHandle<Vec<Request>>) {
    let (endpoint, join) = server(replies);
    (
        Session::new(
            ModelInput {
                name: "Fake provider".into(),
                provider,
                model: "test-model".into(),
                endpoint,
                context: 100_000,
                output: 1024,
            },
            Some(SYNTHETIC_KEY.into()),
            timeout,
        )
        .unwrap(),
        join,
    )
}

pub(crate) fn server(replies: Vec<Reply>) -> (String, thread::JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/test", listener.local_addr().unwrap());
    let join = thread::spawn(move || {
        replies
            .into_iter()
            .map(|reply| {
                let started = Instant::now();
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && started.elapsed() < Duration::from_secs(4) =>
                        {
                            thread::sleep(Duration::from_millis(3))
                        }
                        Err(e) => panic!("test server could not accept request: {e}"),
                    }
                };
                let request = read_request(&mut stream);
                thread::sleep(reply.delay);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                    reply.status,
                    reply.body.len(),
                    reply.headers,
                    reply.body
                );
                request
            })
            .collect()
    });
    (endpoint, join)
}

#[test]
fn supported_apis_send_fixed_test_text_and_use_structured_output() {
    for (provider, response) in [
        (Provider::OpenAi, OPEN_OK),
        (Provider::Anthropic, ANTHROPIC_OK),
    ] {
        let (session, server) = fake(provider, vec![reply(200, response)], Duration::from_secs(3));
        session.test().unwrap();
        let mut requests = server.join().unwrap();
        let request = requests.pop().unwrap();
        assert_eq!(request.body["model"], "test-model");
        assert_eq!(
            request.body["messages"][0]["role"],
            if provider == Provider::OpenAi {
                "system"
            } else {
                "user"
            }
        );
        assert_eq!(
            request.body["messages"].as_array().unwrap().last().unwrap()["content"],
            "測試連線。"
        );
        match provider {
            Provider::OpenAi => {
                assert!(
                    request
                        .headers
                        .contains("authorization: bearer synthetic-test-key")
                );
                assert_eq!(request.body["response_format"]["type"], "json_schema");
                assert_eq!(request.body["max_completion_tokens"], 256);
            }
            Provider::Anthropic => {
                assert!(request.headers.contains("anthropic-version: 2023-06-01"));
                assert!(request.headers.contains("x-api-key: synthetic-test-key"));
                assert_eq!(request.body["tool_choice"]["name"], TOOL_NAME);
                assert_eq!(request.body["max_tokens"], 256);
            }
        }
        assert!(!request.body.to_string().contains(SYNTHETIC_KEY));
    }
}

#[test]
fn compatible_endpoint_can_fall_back_to_json_in_prompt_and_legacy_limit() {
    let (session, server) = fake(
        Provider::OpenAi,
        vec![
            reply(
                400,
                r#"{"error":{"param":"max_completion_tokens","message":"Unknown field"}}"#,
            ),
            reply(
                400,
                r#"{"error":{"param":"response_format","message":"Unsupported response_format"}}"#,
            ),
            reply(200, OPEN_OK),
        ],
        Duration::from_secs(3),
    );
    session.test().unwrap();
    let requests = server.join().unwrap();
    let last = &requests[2].body;
    assert!(last.get("response_format").is_none());
    assert!(last.get("max_completion_tokens").is_none());
    assert_eq!(last["max_tokens"], 256);
    assert!(
        last["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("JSON schema")
    );
}

#[test]
fn anthropic_can_fall_back_to_json_text() {
    let (session, server) = fake(
        Provider::Anthropic,
        vec![
            reply(
                400,
                r#"{"error":{"type":"invalid_request_error","message":"tools are not supported"}}"#,
            ),
            reply(
                200,
                r#"{"stop_reason":"end_turn","content":[{"type":"text","text":"```json\n{\"ok\":true}\n```"}]}"#,
            ),
        ],
        Duration::from_secs(3),
    );
    session.test().unwrap();
    let requests = server.join().unwrap();
    assert!(requests[1].body.get("tools").is_none());
}

#[test]
fn rate_limit_retries_once_and_honors_the_limit() {
    let limited = || Reply {
        headers: "Retry-After: 0\r\n",
        ..reply(429, r#"{"error":{"code":"rate_limit_exceeded"}}"#)
    };
    let (session, server) = fake(
        Provider::Anthropic,
        vec![limited(), reply(200, ANTHROPIC_OK)],
        Duration::from_secs(3),
    );
    session.test().unwrap();
    assert_eq!(server.join().unwrap().len(), 2);
    let (session, server) = fake(
        Provider::OpenAi,
        vec![limited(), limited()],
        Duration::from_secs(3),
    );
    assert_eq!(session.test().unwrap_err().code(), "CLOUD_RATE_LIMIT");
    assert_eq!(server.join().unwrap().len(), 2);
    assert_eq!(retry_delay("2"), Some(Duration::from_secs(2)));
    assert!(retry_delay("Sat, 01 Jan 2000 00:00:00 GMT").is_some());
}

#[test]
fn failed_responses_never_expose_arbitrary_provider_text() {
    let cases = [
        (
            Provider::OpenAi,
            401,
            r#"{"error":{"message":"echo synthetic-test-key-not-a-secret plus transcript-private-text"}}"#,
            "CLOUD_AUTH",
        ),
        (
            Provider::Anthropic,
            403,
            r#"{"error":{"type":"permission_error"}}"#,
            "CLOUD_AUTH",
        ),
        (
            Provider::OpenAi,
            429,
            r#"{"error":{"code":"insufficient_quota"}}"#,
            "CLOUD_QUOTA",
        ),
        (Provider::Anthropic, 200, "broken data", "CLOUD_RESPONSE"),
        (
            Provider::OpenAi,
            200,
            r#"{"choices":[{"finish_reason":"length","message":{"content":"{\"ok\":true}"}}]}"#,
            "CLOUD_TRUNCATED",
        ),
        (
            Provider::Anthropic,
            200,
            r#"{"stop_reason":"max_tokens","content":[]}"#,
            "CLOUD_TRUNCATED",
        ),
        (
            Provider::OpenAi,
            200,
            r#"{"choices":[{"finish_reason":"content_filter","message":{}}]}"#,
            "CLOUD_CONTENT_FILTER",
        ),
        (
            Provider::Anthropic,
            200,
            r#"{"stop_reason":"refusal","content":[]}"#,
            "CLOUD_CONTENT_FILTER",
        ),
    ];
    for (provider, status, body, expected) in cases {
        let (session, server) = fake(provider, vec![reply(status, body)], Duration::from_secs(3));
        let error = session.test().unwrap_err();
        assert_eq!(error.code(), expected);
        assert!(!error.to_string().contains(SYNTHETIC_KEY));
        assert!(!error.to_string().contains("transcript-private-text"));
        server.join().unwrap();
    }
}

#[test]
fn timeout_returns_a_recoverable_error() {
    let (session, server) = fake(
        Provider::OpenAi,
        vec![Reply {
            delay: Duration::from_millis(350),
            ..reply(200, OPEN_OK)
        }],
        Duration::from_millis(120),
    );
    assert_eq!(session.test().unwrap_err().code(), "CLOUD_TIMEOUT");
    server.join().unwrap();
}

#[test]
fn urls_reject_credentials_and_plain_http_off_loopback() {
    for url in [
        "http://example.com/v1/chat/completions",
        "http://localhost.evil.test/v1",
        "https://user:key@example.com/v1",
        "https://example.com/v1?key=secret",
        "https://example.com/v1#fragment",
    ] {
        assert!(endpoint(url).is_err(), "{url}");
    }
    for url in [
        "http://localhost:1234/v1/chat/completions",
        "http://127.0.0.1:1234/v1",
        "http://[::1]/v1",
        "https://example.com/v1/chat/completions",
        "https://example.openai.azure.com/chat/completions?api-version=2024-10-21",
    ] {
        assert!(endpoint(url).is_ok(), "{url}");
    }
    let (session, server) = fake(
        Provider::OpenAi,
        vec![Reply {
            headers: "Location: https://example.invalid/\r\n",
            ..reply(307, "")
        }],
        Duration::from_secs(3),
    );
    assert_eq!(session.test().unwrap_err().code(), "CLOUD_HTTP");
    assert_eq!(server.join().unwrap().len(), 1);
}

fn real_provider(provider: Provider, prefix: &str, default_endpoint: &str) {
    let key = std::env::var(format!("{prefix}_API_KEY"))
        .expect("set the provider API key in the environment");
    let model = std::env::var(format!("{prefix}_MODEL"))
        .expect("set the provider model in the environment");
    let endpoint =
        std::env::var(format!("{prefix}_ENDPOINT")).unwrap_or_else(|_| default_endpoint.into());
    Session::new(
        ModelInput {
            name: "Integration test".into(),
            provider,
            model,
            endpoint,
            context: 100_000,
            output: 1024,
        },
        Some(key),
        Duration::from_secs(45),
    )
    .unwrap()
    .test()
    .unwrap();
}

#[test]
#[ignore = "requires OPENAI_API_KEY and OPENAI_MODEL; sends fixed test text"]
fn openai_with_user_key() {
    real_provider(
        Provider::OpenAi,
        "OPENAI",
        "https://api.openai.com/v1/chat/completions",
    );
}

#[test]
#[ignore = "requires ANTHROPIC_API_KEY and ANTHROPIC_MODEL; sends fixed test text"]
fn anthropic_with_user_key() {
    real_provider(
        Provider::Anthropic,
        "ANTHROPIC",
        "https://api.anthropic.com/v1/messages",
    );
}

#[test]
fn credentials_are_bound_to_the_destination_and_never_serialized_with_a_model() {
    let mut input = ModelInput {
        name: "Example".into(),
        provider: Provider::OpenAi,
        endpoint: "https://example.test/v1/chat/completions".into(),
        model: "test".into(),
        context: 32_000,
        output: 1024,
    };
    let stored = json!([credential_target(&input), SYNTHETIC_KEY]).to_string();
    assert_eq!(
        matching_key(Some(&stored), &input).as_deref(),
        Some(SYNTHETIC_KEY)
    );
    input.endpoint = "https://other.test/v1/chat/completions".into();
    assert!(matching_key(Some(&stored), &input).is_none());
    let model = Model {
        id: "cloud-example".into(),
        input,
        revision: "revision".into(),
        has_key: true,
    };
    let view = json!(model);
    assert_eq!(view["hasKey"], true);
    assert!(!view.to_string().contains(SYNTHETIC_KEY));
    assert!(view.get("revision").is_none());
}

fn choices_session(provider: Provider, endpoint: String, key: Option<&str>) -> Session {
    Session::new(
        ModelInput {
            name: "Fake provider".into(),
            provider,
            model: String::new(),
            endpoint,
            context: 100_000,
            output: 1024,
        },
        key.map(str::to_owned),
        Duration::from_secs(3),
    )
    .unwrap()
}

#[test]
fn anthropic_model_list_pages_and_fills_sizes() {
    let (endpoint, server) = server(vec![
        reply(
            200,
            r#"{"data":[{"id":"claude-opus-5-5","display_name":"Claude Opus 5.5","max_input_tokens":1000000,"max_tokens":128000}],"has_more":true,"last_id":"claude-opus-5-5"}"#,
        ),
        reply(
            200,
            r#"{"data":[{"id":"claude-haiku-5-5","display_name":"Claude Haiku 5.5","max_input_tokens":1000000,"max_tokens":64000}],"has_more":false,"last_id":"claude-haiku-5-5"}"#,
        ),
    ]);
    let endpoint = endpoint.replace("/test", "/v1/messages");
    let models = choices_session(Provider::Anthropic, endpoint, Some(SYNTHETIC_KEY))
        .models()
        .unwrap();
    assert_eq!(
        models[0],
        ModelChoice {
            id: "claude-opus-5-5".into(),
            name: Some("Claude Opus 5.5".into()),
            context: Some(1_000_000),
            output: Some(128_000),
        }
    );
    assert_eq!(models[1].id, "claude-haiku-5-5");
    let requests = server.join().unwrap();
    assert!(requests[0].headers.starts_with("get /v1/models?limit=1000 "));
    assert!(requests[1].headers.starts_with("get /v1/models?limit=1000&after_id=claude-opus-5-5 "));
    assert!(requests[0].headers.contains(&format!("x-api-key: {SYNTHETIC_KEY}")));
    assert!(requests[0].headers.contains("anthropic-version: 2023-06-01"));
}

#[test]
fn compatible_model_list_drops_non_chat_models_and_sorts() {
    let (endpoint, server) = server(vec![reply(
        200,
        r#"{"data":[{"id":"gpt-5"},{"id":"text-embedding-3-small"},{"id":"whisper-1"},{"id":"gpt-4.1-mini"},{"id":"gpt-5"}]}"#,
    )]);
    let endpoint = endpoint.replace("/test", "/v1/chat/completions");
    let models = choices_session(Provider::OpenAi, endpoint, None).models().unwrap();
    let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["gpt-4.1-mini", "gpt-5"]);
    assert!(models.iter().all(|m| m.context.is_none() && m.output.is_none()));
    let requests = server.join().unwrap();
    assert!(requests[0].headers.starts_with("get /v1/models "));
    assert!(!requests[0].headers.contains("authorization"));
}

#[test]
fn model_list_reports_unsupported_endpoints_and_bad_keys() {
    assert_eq!(models_path(Provider::OpenAi, "/openai/deployments/x/chat/completions", true), None);
    assert_eq!(models_path(Provider::OpenAi, "/v1/responses", false), None);
    assert_eq!(models_path(Provider::Anthropic, "/v1/messages/", false).as_deref(), Some("/v1/models"));
    let code = |e: AppError| match e {
        AppError::Coded { code, .. } => code,
        other => panic!("unexpected error {other:?}"),
    };
    let (endpoint, server) = server(vec![reply(404, "{}"), reply(401, "{}")]);
    let endpoint = endpoint.replace("/test", "/v1/chat/completions");
    let session = choices_session(Provider::OpenAi, endpoint, Some(SYNTHETIC_KEY));
    assert_eq!(code(session.models().unwrap_err()), "CLOUD_MODELS_UNSUPPORTED");
    assert_eq!(code(session.models().unwrap_err()), "CLOUD_AUTH");
    server.join().unwrap();
}

#[test]
fn forced_tool_choice_rejection_falls_back_to_json_text() {
    let (session, server) = fake(
        Provider::Anthropic,
        vec![
            reply(
                400,
                r#"{"error":{"type":"invalid_request_error","message":"tool_choice of type 'tool' cannot be used with this model"}}"#,
            ),
            reply(
                200,
                r#"{"stop_reason":"end_turn","content":[{"type":"text","text":"{\"ok\":true}"}]}"#,
            ),
        ],
        Duration::from_secs(3),
    );
    session.test().unwrap();
    let requests = server.join().unwrap();
    assert!(requests[1].body.get("tool_choice").is_none());
}
