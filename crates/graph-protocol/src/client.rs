use graffitty_session_transport::local_json::Stream;
use serde_json::{Value, json};
use std::{
    fmt,
    io::{self, BufRead, BufReader, Read, Write},
    time::Duration,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const MAX_REQUEST: usize = 4 * 1024 * 1024;
pub const MAX_MESSAGE: u64 = MAX_REQUEST as u64 + 68 * 1024;
/// The host sends a keepalive every 5 seconds while the graph is unchanged.
const WATCH_TIMEOUT: Duration = Duration::from_secs(15);

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    if reader.take(MAX_MESSAGE + 1).read_until(b'\n', &mut bytes)? == 0 {
        return Ok(None);
    }
    if bytes.len() as u64 > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "API message too large",
        ));
    }
    if bytes.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Incomplete API message",
        ));
    }
    Ok(Some(bytes))
}

/// An injectable transport; tests and applications with their own context resolver
/// can use a closure without reimplementing node lifecycle or delivery handling.
pub trait Rpc {
    fn call(&self, method: &str, params: Value) -> Result<Value>;
}
impl<F: Fn(&str, Value) -> Result<Value>> Rpc for F {
    fn call(&self, method: &str, params: Value) -> Result<Value> {
        self(method, params)
    }
}

#[derive(Clone)]
pub struct Client {
    endpoint: String,
    token: String,
    timeout: Duration,
}
impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("endpoint", &self.endpoint)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub fn new(endpoint: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            token: token.into(),
            timeout: Duration::from_secs(5),
        }
    }
    /// The pane this process runs in. Inside tmux the inherited variables may
    /// belong to another pane, so the pane is claimed instead (OSC 4723).
    pub fn from_env() -> Result<Self> {
        if let Some((endpoint, token)) = crate::tmux_context()? {
            return Ok(Self::new(endpoint, token));
        }
        let endpoint = std::env::var("GRAFFITTY_SOCKET").unwrap_or_default();
        let token = std::env::var("GRAFFITTY_TOKEN").unwrap_or_default();
        if endpoint.is_empty() || token.is_empty() {
            return Err("Run inside a Graffitty pane (GRAFFITTY_SOCKET/TOKEN required)".into());
        }
        Ok(Self::new(endpoint, token))
    }
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Calls `on_change` once the subscription is ready and after every graph
    /// change, until it returns `false`. Blocks between changes and fails when
    /// the host disconnects or stays silent for 15 seconds.
    pub fn watch_graph(&self, on_change: impl FnMut() -> bool) -> Result<()> {
        self.watch(WATCH_TIMEOUT, on_change)
    }

    fn watch(&self, silence: Duration, mut on_change: impl FnMut() -> bool) -> Result<()> {
        const METHOD: &str = "graph.watch";
        let (id, mut reader) = self.send(METHOD, json!({}))?;
        let ready = next_notification(&mut reader)?;
        if ready["id"] != id {
            return Err("Mismatched API response ID".into());
        }
        if response(METHOD, ready)?["watching"] != true {
            return Err("Invalid graph subscription response".into());
        }
        reader.get_ref().set_read_timeout(Some(silence))?;
        while on_change() {
            loop {
                let event = next_notification(&mut reader)?;
                if !event["params"].is_object() {
                    return Err("Invalid graph notification params".into());
                }
                match event["method"].as_str() {
                    Some("graph.changed") => break,
                    Some("graph.keepalive") => {}
                    _ => return Err("Invalid graph notification".into()),
                }
            }
        }
        Ok(())
    }

    /// Preserve the RPC envelope for CLI/MCP callers that present host errors as JSON.
    pub fn exchange(&self, method: &str, params: Value) -> Result<Value> {
        let (id, mut reader) = self.send(method, params)?;
        let bytes = read_message(&mut reader)?.ok_or("Host closed the API connection")?;
        let value: Value = serde_json::from_slice(&bytes)?;
        if value.get("id") != Some(&json!(id)) {
            return Err("Mismatched API response ID".into());
        }
        if !value.is_object() || (value.get("result").is_some() == value.get("error").is_some()) {
            return Err("Invalid API response".into());
        }
        Ok(value)
    }

    /// Connects and writes one request; returns its ID and the reply stream.
    fn send(&self, method: &str, params: Value) -> Result<(String, BufReader<Stream>)> {
        if !params.is_object() {
            return Err("Expected a JSON object".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let request =
            json!({"id":id,"version":1,"token":self.token,"method":method,"params":params});
        let mut bytes = serde_json::to_vec(&request)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_REQUEST {
            return Err(format!("API request is {} bytes; Graffitty accepts at most {MAX_REQUEST}. Save long content to a file and send its path.", bytes.len()).into());
        }
        let mut socket = Stream::connect(&self.endpoint)?;
        socket.set_read_timeout(Some(self.timeout))?;
        socket.set_write_timeout(Some(self.timeout))?;
        socket.grow_send_buffer(bytes.len());
        socket.write_all(&bytes)?;
        Ok((id, BufReader::new(socket)))
    }
}
impl Rpc for Client {
    fn call(&self, method: &str, params: Value) -> Result<Value> {
        response(method, self.exchange(method, params)?)
    }
}

fn next_notification(reader: &mut impl BufRead) -> Result<Value> {
    let bytes = read_message(reader)
        .map_err(|error| match error.kind() {
            // Unix reports an expired socket timeout as WouldBlock.
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                io::Error::new(io::ErrorKind::TimedOut, "Graph subscription timed out")
            }
            _ => error,
        })?
        .ok_or("Host closed the API connection")?;
    let value: Value = serde_json::from_slice(&bytes)?;
    if value["version"] != 1 {
        return Err("Unsupported graph subscription version".into());
    }
    Ok(value)
}

pub fn response(method: &str, value: Value) -> Result<Value> {
    if let Some(error) = value.get("error") {
        return Err(format!(
            "{method}: {}",
            error["message"].as_str().unwrap_or("Host rejected request")
        )
        .into());
    }
    value
        .get("result")
        .cloned()
        .ok_or_else(|| "Invalid API response".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread::JoinHandle};

    /// Accepts one subscription, sends `reply` with its request ID, then `events`.
    /// The host keeps the connection open until the client leaves if `hold` is set.
    fn host(mut reply: Value, events: Vec<Value>, hold: bool) -> (Client, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("tcp://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let request: Value =
                serde_json::from_slice(&read_message(&mut reader).unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], "graph.watch");
            assert_eq!(request["version"], 1);
            assert_eq!(request["token"], "token");
            assert_eq!(request["params"], json!({}));
            if reply.get("id").is_none() {
                reply["id"] = request["id"].clone();
            }
            // One write also covers several messages arriving in one read.
            let mut lines = format!("{reply}\n");
            for event in events {
                lines += &format!("{event}\n");
            }
            socket.write_all(lines.as_bytes()).unwrap();
            if hold {
                let _ = reader.read(&mut [0]);
            }
        });
        (Client::new(endpoint, "token"), thread)
    }

    fn ready() -> Value {
        json!({"version":1,"result":{"watching":true}})
    }

    fn event(name: &str) -> Value {
        json!({"version":1,"method":format!("graph.{name}"),"params":{}})
    }

    #[test]
    fn watch_reports_ready_and_changes_until_the_callback_stops() {
        for (stop, events) in [
            (1, vec![]),
            (
                3,
                vec![
                    event("keepalive"),
                    event("changed"),
                    event("keepalive"),
                    event("changed"),
                ],
            ),
        ] {
            let (client, thread) = host(ready(), events, true);
            let mut calls = 0;
            client
                .watch_graph(|| {
                    calls += 1;
                    calls < stop
                })
                .unwrap();
            assert_eq!(calls, stop);
            thread.join().unwrap();
        }
    }

    #[test]
    fn watch_rejects_invalid_replies_before_the_first_callback() {
        for (reply, expected) in [
            (json!({"version":2,"result":{"watching":true}}), "version"),
            (
                json!({"version":1,"id":"other","result":{"watching":true}}),
                "response ID",
            ),
            (json!({"version":1,"result":{}}), "subscription response"),
            (
                json!({"version":1,"error":{"message":"Permission denied"}}),
                "Permission denied",
            ),
        ] {
            let (client, thread) = host(reply, vec![], true);
            let error = client.watch_graph(|| panic!("not ready")).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
            thread.join().unwrap();
        }
    }

    #[test]
    fn watch_rejects_invalid_notifications_and_a_closed_host() {
        for (events, expected) in [
            (vec![event("other")], "graph notification"),
            (
                vec![json!({"version":1,"method":"graph.changed"})],
                "notification params",
            ),
            (
                vec![json!({"version":2,"method":"graph.changed","params":{}})],
                "version",
            ),
            (vec![], "closed"),
        ] {
            let hold = !events.is_empty();
            let (client, thread) = host(ready(), events, hold);
            let mut calls = 0;
            let error = client
                .watch_graph(|| {
                    calls += 1;
                    true
                })
                .unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
            assert_eq!(calls, 1);
            thread.join().unwrap();
        }
    }

    #[test]
    fn watch_times_out_when_the_host_is_silent() {
        let (client, thread) = host(ready(), vec![event("keepalive")], true);
        let error = client
            .watch(Duration::from_millis(50), || true)
            .unwrap_err();
        assert!(error.to_string().contains("timed out"), "{error}");
        thread.join().unwrap();
    }
}
