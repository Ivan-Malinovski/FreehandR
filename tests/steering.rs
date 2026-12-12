//! Real WebSocket upgrades, steering, interruption and HTTP fallback over loopback.
use freehand::{
    pyjson,
    runtime::agent::{Agent, TurnError},
    util,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tokio_tungstenite::tungstenite::{accept, Message, WebSocket};

fn session() -> (tempfile::TempDir, Agent, TcpListener) {
    let tmp = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let cfg = json!({"api_base":format!("http://{}/v1",server.local_addr().unwrap()),"model":"gpt-6.1-sol",
        "mid_turn_steering":true,"auth":"none","workdir":tmp.path(),"stream_idle_timeout_ms":3000,
        "stream_max_retries":0,"request_max_retries":0,"unbounded_connection_retries":false});
    util::write_json_ascii(&tmp.path().join("config.json"), &cfg).unwrap();
    std::fs::write(tmp.path().join("prompt.md"), "offline\n").unwrap();
    let mut a = Agent::new(tmp.path()).unwrap();
    a.log_to_stderr = false;
    a.steerable = true;
    a.start().unwrap();
    (tmp, a, server)
}
type Socket = WebSocket<TcpStream>;

fn read(sock: &mut Socket) -> Value {
    let msg = sock.read().unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}
fn send(sock: &mut Socket, v: Value) {
    sock.send(Message::text(pyjson::dumps(&v))).unwrap();
}
fn incoming(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match listener.accept() {
            Ok((sock, _)) => {
                sock.set_nonblocking(false).unwrap();
                sock.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
                return sock;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(4))
            }
            Err(e) => panic!("waiting for loopback client: {e}"),
        }
    }
}
fn start(listener: &TcpListener) -> (Socket, Value) {
    let mut sock = accept(incoming(listener)).unwrap();
    let msg = read(&mut sock);
    assert_eq!(msg["type"], "response.create");
    assert!(msg.get("stream").is_none() && msg.get("background").is_none());
    send(&mut sock, json!({"type":"response.created","response":{"id":"resp-1"}}));
    (sock, msg)
}
fn say(text: &str) -> Value {
    json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]})
}
fn finish(sock: &mut Socket, item: Value) {
    send(sock, json!({"type":"response.output_item.done","output_index":0,"item":item}));
    send(
        sock,
        json!({"type":"response.completed","response":{"status":"completed",
        "usage":{"input_tokens":100,"output_tokens":10}}}),
    );
}

#[test]
fn a_continuation_inserts_the_accepted_message_once_and_counts_each_response() {
    let (tmp, mut a, server) = session();
    let shared = a.shared.clone();
    let fake = thread::spawn(move || {
        let (mut sock, _) = start(&server);
        shared.queue_message("change it", vec![]);
        let msg = read(&mut sock);
        assert_eq!(msg, json!({"type":"response.steer","previous_response_id":"resp-1","input":"change it"}));
        assert!(!shared.unqueue("change it"));
        send(&mut sock, json!({"type":"response.steer.accepted"}));
        finish(&mut sock, say("first"));
        send(&mut sock, json!({"type":"response.created","response":{"id":"resp-2"}}));
        finish(&mut sock, say("next"));
    });
    let (status, reply) = a.submit("begin", vec![], true).unwrap();
    fake.join().unwrap();
    assert_eq!(status, "replied");
    assert!(reply.ends_with("next"));
    assert_eq!(a.meta["model_calls"], 2);
    assert_eq!(a.meta["input_tokens"], 200);
    assert!(a.shared.take_pending().is_empty());
    let items = a.items.iter().filter(|i| i["role"] != "developer").collect::<Vec<_>>();
    assert_eq!(items[items.len() - 2]["role"], "user");
    assert_eq!(items[items.len() - 2]["content"][0]["text"], "change it");
    let log = std::fs::read_to_string(tmp.path().join("log/journal.jsonl")).unwrap();
    let lines = log.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    assert_eq!(lines.filter(|r| r["kind"] == "user" && r["steered"] == true && r["text"] == "change it").count(), 1);
}

#[test]
fn an_accepted_message_at_a_tool_call_waits_for_the_next_model_request() {
    let (_tmp, mut a, server) = session();
    let shared = a.shared.clone();
    let fake = thread::spawn(move || {
        let (mut sock, _) = start(&server);
        shared.queue_message("after command", vec![]);
        assert_eq!(read(&mut sock)["input"], "after command");
        send(&mut sock, json!({"type":"response.steer.accepted"}));
        finish(
            &mut sock,
            json!({"type":"function_call","id":"cmd","call_id":"id","name":"bash",
            "arguments":r#"{"command":"echo test"}"#}),
        );
        let (mut second, create) = start(&server);
        finish(&mut second, say("done"));
        create
    });
    let (_, reply) = a.submit("begin", vec![], true).unwrap();
    let next = fake.join().unwrap()["input"].to_string();
    assert_eq!(reply, "done");
    assert!(next.find("function_call_output").unwrap() < next.find("after command").unwrap());
    assert_eq!(next.matches("after command").count(), 1);
    assert!(a.shared.take_pending().is_empty());
}

fn request(stream: &mut TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut start = String::new();
    reader.read_line(&mut start).unwrap();
    let mut size = 0;
    for header in reader.by_ref().lines().map_while(Result::ok) {
        if header.is_empty() {
            break;
        }
        if let Some(n) = header.to_lowercase().strip_prefix("content-length: ") {
            size = n.parse::<usize>().unwrap();
        }
    }
    reader.read_exact(&mut vec![0; size]).unwrap();
    start
}

fn http_reply(mut stream: TcpStream) {
    assert!(request(&mut stream).starts_with("POST "));
    let body = json!({"status":"completed","output":[say("via HTTP")]}).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

#[test]
fn a_refused_upgrade_is_reported_and_stays_on_http_for_the_session() {
    let (_tmp, mut a, server) = session();
    let notices = Arc::new(Mutex::new(vec![]));
    let capture = notices.clone();
    a.observer = Some(Box::new(move |k, d| {
        if k == "transport_fallback" {
            capture.lock().unwrap().push(d.clone())
        }
    }));
    let fake = thread::spawn(move || {
        let mut s = incoming(&server);
        assert!(request(&mut s).starts_with("GET /v1/responses "));
        s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").unwrap();
        drop(s);
        for _ in 0..2 {
            http_reply(incoming(&server));
        }
    });
    for text in ["one", "two"] {
        assert_eq!(a.submit(text, vec![], true).unwrap().1, "via HTTP");
    }
    fake.join().unwrap();
    let events = notices.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["detail"], "WebSocket mode refused (HTTP 404).");
}

#[test]
fn cancel_stops_an_incomplete_handshake_without_starting_an_http_fallback() {
    let (_tmp, mut a, server) = session();
    let shared = a.shared.clone();
    let (tx, rx) = mpsc::channel();
    let fake = thread::spawn(move || {
        let mut stream = incoming(&server);
        assert!(request(&mut stream).starts_with("GET "));
        shared.cancel();
        let _ = rx.recv_timeout(Duration::from_secs(4));
    });
    let begin = Instant::now();
    assert!(matches!(a.submit("go", vec![], true), Err(TurnError::Cancelled)));
    tx.send(()).unwrap();
    fake.join().unwrap();
    assert!(begin.elapsed() < Duration::from_secs(2));
}

#[test]
fn messages_queued_before_created_wait_for_the_id_and_a_refusal_keeps_them_queued() {
    let (_tmp, mut a, server) = session();
    let shared = a.shared.clone();
    let fake = thread::spawn(move || {
        let mut sock = accept(incoming(&server)).unwrap();
        assert_eq!(read(&mut sock)["type"], "response.create");
        shared.queue_message("too soon", vec![]);
        send(&mut sock, json!({"type":"response.created","response":{"id":"later"}}));
        assert_eq!(read(&mut sock), json!({"type":"response.steer","previous_response_id":"later","input":"too soon"}));
        finish(&mut sock, say("original"));
        send(&mut sock, json!({"type":"response.steer.failed"}));
    });
    assert_eq!(a.submit("begin", vec![], true).unwrap().1, "original");
    fake.join().unwrap();
    assert!(a.shared.unqueue("too soon"));
    assert!(a.shared.take_pending().is_empty());
}

#[test]
fn a_handshake_error_keeps_its_body_even_if_it_arrives_after_the_headers() {
    use freehand::runtime::agent::CallFail;
    let (_tmp, mut a, server) = session();
    let fake = thread::spawn(move || {
        let mut stream = incoming(&server);
        assert!(request(&mut stream).starts_with("GET "));
        let text = r#"{"error":{"code":"insufficient_quota","message":"check balance"}}"#;
        write!(stream, "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\n\r\n", text.len()).unwrap();
        thread::sleep(Duration::from_millis(60));
        let _ = stream.write_all(text.as_bytes());
    });
    let result = a.call_model();
    fake.join().unwrap();
    let Err(CallFail::Model(err)) = result else { panic!("expected a non-retryable response") };
    assert_eq!(err.status, 429);
    assert_eq!(err.code.as_deref(), Some("insufficient_quota"));
}

#[test]
fn a_server_only_sending_pings_uses_the_stream_retry_before_http() {
    let (_tmp, mut a, server) = session();
    a.cfg.insert("stream_idle_timeout_ms".into(), json!(300));
    a.cfg.insert("stream_max_retries".into(), json!(1));
    let fake = thread::spawn(move || {
        let (mut ws, _) = start(&server);
        let began = Instant::now();
        loop {
            if ws.send(Message::Ping(Default::default())).is_err() || !matches!(ws.read(), Ok(Message::Pong(_))) {
                break;
            }
            assert!(began.elapsed() < Duration::from_secs(5), "the client kept answering pings");
            thread::sleep(Duration::from_millis(25));
        }
        assert!(began.elapsed() >= Duration::from_millis(900));
        let (mut ws, _) = start(&server);
        finish(&mut ws, say("done"));
    });
    let reply = a.submit("begin", vec![], true).unwrap();
    fake.join().unwrap();
    assert_eq!(reply.1, "done");
}
