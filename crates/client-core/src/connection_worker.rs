//! Own the socket and request correlation away from a frontend's render loop.
use crate::{
    client::{Client, Event},
    server::Connection,
};
use anyhow::{Result, anyhow};
use graffitty_protocol::SessionId;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};

enum Command {
    Json(Value),
    Input(SessionId, Vec<u8>),
    Binary(Value, Vec<u8>),
}
pub struct Worker {
    input: SyncSender<Command>,
    pub output: Receiver<Result<Event, String>>,
    pub server_pid: Option<u32>,
    pub peer_pid: Option<u32>,
}
fn subscribe_sessions(value: &Value) -> Option<Vec<SessionId>> {
    let object = value.as_object()?;
    if object.get("type").and_then(Value::as_str) != Some("subscribe") {
        return None;
    }
    object
        .get("sessions")
        .and_then(Value::as_array)?
        .iter()
        .map(|id| id.as_u64().map(SessionId))
        .collect()
}

fn send_json(
    client: &mut Client,
    requests: &mut BTreeMap<u64, Value>,
    mut value: Value,
) -> Result<()> {
    if let Some(original) = value.as_object_mut().and_then(|v| v.remove("request")) {
        requests.insert(client.request_async(value)?, original);
    } else if let Some(sessions) = subscribe_sessions(&value) {
        client.subscribe(&sessions)?;
    } else {
        client.send(&value)?;
    }
    Ok(())
}

impl Worker {
    pub fn new(connection: Connection) -> Self {
        let server_pid = connection.server_pid;
        Self::spawn(connection, server_pid, |connection| &mut connection.client)
    }
    fn spawn<T>(mut owner: T, server_pid: Option<u32>, client: fn(&mut T) -> &mut Client) -> Self
    where
        T: Send + 'static,
    {
        let (input, commands) = mpsc::sync_channel(128);
        let (events, output) = mpsc::sync_channel(64);
        let peer_pid = client(&mut owner).local_peer_pid();
        std::thread::Builder::new()
            .name("session-connection".into())
            .spawn(move || {
                let client = client(&mut owner);
                let mut requests = BTreeMap::new();
                let result = (|| -> Result<()> {
                    loop {
                        for _ in 0..128 {
                            match commands.try_recv() {
                                Ok(Command::Json(value)) => {
                                    send_json(client, &mut requests, value)?;
                                }
                                Ok(Command::Binary(mut value, bytes)) => {
                                    if let Some(original) =
                                        value.as_object_mut().and_then(|v| v.remove("request"))
                                    {
                                        requests.insert(
                                            client.request_binary_async(value, &bytes)?,
                                            original,
                                        );
                                    } else {
                                        client.send_binary(&value, &bytes)?;
                                    }
                                }
                                Ok(Command::Input(id, bytes)) => client.input(id, &bytes)?,
                                Err(mpsc::TryRecvError::Empty) => break,
                                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                            }
                        }
                        for event in client.poll()? {
                            if events.send(Ok(event)).is_err() {
                                return Ok(());
                            }
                        }
                        let ids: Vec<_> = requests.keys().copied().collect();
                        for id in ids {
                            if let Some(mut reply) = client.take_reply_message(id) {
                                reply["request"] = requests.remove(&id).unwrap();
                                if events.send(Ok(Event::Message(reply))).is_err() {
                                    return Ok(());
                                }
                            }
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                })();
                if let Err(error) = result {
                    let _ = events.send(Err(error.to_string()));
                }
            })
            .expect("Start session connection worker");
        Self {
            input,
            output,
            server_pid,
            peer_pid,
        }
    }
    pub fn send(&self, value: Value) -> Result<()> {
        self.input
            .try_send(Command::Json(value))
            .map_err(|_| anyhow!("Session command queue is full or closed"))
    }
    pub fn binary(&self, header: Value, bytes: Vec<u8>) -> Result<()> {
        self.input.try_send(Command::Binary(header, bytes))
            .map_err(|_| anyhow!("Session command queue is full or closed"))
    }
    pub fn input(&self, session: SessionId, bytes: Vec<u8>) -> Result<()> {
        self.input
            .try_send(Command::Input(session, bytes))
            .map_err(|_| anyhow!("Session input queue is full or closed"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::transport::ClientTransport;
    use graffitty_transport::ipc::{self, Packet};
    use serde_json::json;
    use std::{io, time::Instant};

    fn read_packet(server: &mut ipc::Peer) -> Packet {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match server.read() {
                Ok(packet) => return packet,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                Err(err) => panic!("unexpected read error: {err}"),
            }
        }
    }

    #[test]
    fn subscribe_through_worker_tracks_sessions_and_triggers_terminal_resync() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("worker-subscribe-resync");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let client = Client::new(ClientTransport::Local(peer));
        let worker = Worker::spawn(client, None, |client| client);

        worker
            .send(json!({"type": "subscribe", "sessions": [8]}))
            .unwrap();
        let Packet::Text(sub) = read_packet(&mut server) else {
            panic!("expected subscribe")
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&sub).unwrap(),
            json!({"type": "subscribe", "sessions": [8]})
        );

        let gap = |id: u64| {
            json!({
                "type": "terminal", "session": id, "columns": 20, "rows": 5,
                "limits": graffitty_terminal_core::TerminalLimits::default(),
                "scene": {"revision": 4, "base": 3, "snapshot": false, "replace": false,
                          "offset": 0, "total": 1, "graphics_bytes": 0, "commit": true}
            })
        };
        server
            .send(Packet::Binary(
                graffitty_protocol::pack(&gap(7), b"x").unwrap(),
            ))
            .unwrap();
        server
            .send(Packet::Binary(
                graffitty_protocol::pack(&gap(8), b"y").unwrap(),
            ))
            .unwrap();

        let mut errors = Vec::new();
        while errors.len() < 2 {
            let event = worker
                .output
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            if let Event::Message(value) = event
                && value["type"] == "terminal_replica_error"
            {
                errors.push(value["session"].as_u64().unwrap());
            }
        }
        assert_eq!(errors, [7, 8]);

        let Packet::Text(resync) = read_packet(&mut server) else {
            panic!("expected terminal_resync")
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&resync).unwrap(),
            json!({"type": "terminal_resync", "session": 8})
        );

        worker
            .send(json!({"type": "subscribe", "sessions": []}))
            .unwrap();
        let Packet::Text(unsub) = read_packet(&mut server) else {
            panic!("expected unsubscribe")
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&unsub).unwrap(),
            json!({"type": "subscribe", "sessions": []})
        );

        server
            .send(Packet::Binary(
                graffitty_protocol::pack(&gap(8), b"z").unwrap(),
            ))
            .unwrap();
        loop {
            let event = worker
                .output
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            if let Event::Message(value) = event
                && value["type"] == "terminal_replica_error"
            {
                assert_eq!(value["session"], 8);
                break;
            }
        }

        worker.send(json!({"type": "ping"})).unwrap();
        let Packet::Text(ping) = read_packet(&mut server) else {
            panic!("expected ping without unsubscribed resync")
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&ping).unwrap(),
            json!({"type": "ping"})
        );
    }
}
