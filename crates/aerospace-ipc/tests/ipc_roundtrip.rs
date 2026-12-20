use aerospace_ipc::{send_request, ClientRequest, PipeListener, ServerAnswer};
use std::thread;
use std::time::Duration;

#[test]
fn named_pipe_handshake_and_roundtrip() {
    let pipe_name = format!(r"\\.\pipe\aerospace-win-test-{}", std::process::id());
    let server_pipe = pipe_name.clone();

    let handle = thread::spawn(move || {
        let listener = PipeListener::new(server_pipe);
        let mut conn = listener.accept().expect("accept client");
        conn.server_handshake().expect("server handshake");
        let req: ClientRequest = conn.read_frame().expect("read request");
        assert_eq!(req.args, vec!["list-monitors", "--json"]);
        assert_eq!(req.window_id, Some(42));
        let ans = ServerAnswer {
            exit_code: 0,
            stdout: "[{\"monitor-id\":1}]".to_string(),
            stderr: String::new(),
            server_version_and_hash: "0.20.0-win.1".to_string(),
        };
        conn.write_frame(&ans).expect("write answer");
    });

    thread::sleep(Duration::from_millis(50));

    let req = ClientRequest {
        args: vec!["list-monitors".into(), "--json".into()],
        stdin: String::new(),
        window_id: Some(42),
        workspace: None,
    };
    let ans = send_request(&pipe_name, &req).expect("client roundtrip");
    assert_eq!(ans.exit_code, 0);
    assert_eq!(ans.stdout, "[{\"monitor-id\":1}]");
    handle.join().unwrap();
}

#[test]
fn named_pipe_subscribe_streaming() {
    let pipe_name = format!(r"\\.\pipe\aerospace-win-sub-test-{}", std::process::id());
    let server_pipe = pipe_name.clone();

    let handle = thread::spawn(move || {
        let listener = PipeListener::new(server_pipe);
        let mut conn = listener.accept().expect("accept subscriber");
        conn.server_handshake().expect("handshake");
        let req: ClientRequest = conn.read_frame().expect("read subscribe req");
        assert_eq!(req.args, vec!["subscribe", "mode-changed"]);
        for mode in ["main", "service", "main"] {
            let ev = serde_json::json!({ "_event": "mode-changed", "mode": mode });
            conn.write_frame(&ev).expect("write event frame");
        }
    });

    thread::sleep(Duration::from_millis(50));

    let mut client = aerospace_ipc::PipeStream::connect(&pipe_name).expect("connect");
    client.client_handshake().expect("client handshake");
    client
        .write_frame(&ClientRequest {
            args: vec!["subscribe".into(), "mode-changed".into()],
            stdin: String::new(),
            window_id: None,
            workspace: None,
        })
        .expect("send subscribe");

    let mut modes = Vec::new();
    for _ in 0..3 {
        let raw = client.read_raw_frame().expect("read event");
        let val: serde_json::Value = serde_json::from_slice(&raw).expect("parse json");
        modes.push(val["mode"].as_str().unwrap().to_string());
    }
    assert_eq!(modes, vec!["main", "service", "main"]);
    handle.join().unwrap();
}
