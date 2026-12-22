// The Windows helper registers the app before it reads the first command.
#![cfg(any(target_os = "macos", target_os = "linux"))]

#[test]
fn empty_title_is_answered_before_the_notification_pipe_closes() {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    let mut child = Command::new(env!("CARGO_BIN_EXE_gft"))
        .arg("--desktop-notification")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (send, receive) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut lines = BufReader::new(output).lines();
        let _ = send.send(lines.next());
        lines.next()
    });
    let request = br#"{"show":{"native_id":"smoke","title":""}}"#;
    let sent = input.write_all(request).and_then(|_| input.write_all(b"\n")).and_then(|_| input.flush());
    let response = receive.recv_timeout(Duration::from_secs(10));
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("notification helper did not exit after EOF");
        }
        thread::sleep(Duration::from_millis(10));
    };
    sent.unwrap();
    assert!(status.success(), "{status}");
    let line = response.expect("response before EOF").expect("one line").unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&line).unwrap(),
        serde_json::json!({"native_id":"smoke", "error":"Notification title is empty"}));
    assert!(reader.join().unwrap().is_none(), "unexpected second response");
}
