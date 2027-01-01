//! Pane selection with tmux client context for editor boundary handoffs.
use serde_json::{Value, json};
use std::{collections::HashMap, process::Command, time::Duration};

#[derive(usage_rs::Args)]
pub struct SelectPane {
    /// Select the neighbor on a side: left, right, above or below, then an
    /// optional ":PANE" to start from (tN or cN or :tab.pane), as in "left:t3".
    #[usage(long, value_name = "SIDE[:PANE]")]
    pub side: Option<String>,
    /// Short for --side left.
    #[usage(short = 'L')]
    pub left: bool,
    /// Short for --side below.
    #[usage(short = 'D')]
    pub down: bool,
    /// Short for --side above.
    #[usage(short = 'U')]
    pub up: bool,
    /// Short for --side right.
    #[usage(short = 'R')]
    pub right: bool,
    /// Select a pane (tN or cN or :tab.pane); with a side, use it as the starting pane.
    #[usage(short = 't', long)]
    pub target: Option<String>,
    /// Originating tmux client's terminal; supplied by the tmux key binding.
    #[usage(long)]
    pub client_tty: Option<String>,
}

impl SelectPane {
    pub fn params(&self) -> Result<Value, String> {
        const ONE_SIDE: &str = "Choose only one of --side, -L, -D, -U or -R";
        let mut params = json!({});
        let mut start = None;
        if let Some(side) = &self.side {
            let (side, pane) = side.split_once(':').unwrap_or((side, ""));
            params["direction"] = json!(match side {
                "left" | "right" => side,
                "above" => "up",
                "below" => "down",
                _ => return Err("--side takes left, right, above or below, then an optional :PANE".into()),
            });
            start = Some(pane).filter(|pane| !pane.is_empty());
        }
        for (selected, direction) in [
            (self.left, "left"), (self.down, "down"),
            (self.up, "up"), (self.right, "right"),
        ] {
            if selected {
                if params.get("direction").is_some() {
                    return Err(ONE_SIDE.into());
                }
                params["direction"] = json!(direction);
            }
        }
        if let Some(target) = &self.target {
            if target.is_empty() {
                return Err("Expected a pane target after -t".into());
            }
            if start.is_some() {
                return Err("--side already names the starting pane; drop -t".into());
            }
            start = Some(target.as_str());
        }
        if let Some(start) = start {
            params["target"] = json!(start);
        }
        if let Some(tty) = &self.client_tty {
            params["client_tty"] = json!(tty);
        }
        Ok(params)
    }
}

pub fn select_pane(options: SelectPane) -> Value {
    let mut params = match options.params() {
        Ok(params) => params,
        Err(message) => return super::error("invalid_params", message),
    };
    let mut env: HashMap<String, String> = std::env::vars().collect();
    let mut client_tty = options.client_tty;
    // Existing tmux servers can acquire their Graffitty context on attachment.
    // Read it only at the outer edge, never register or poll an editor adapter.
    if let (Some(tmux), Some(pane)) = (env.get("TMUX"), env.get("TMUX_PANE")) {
        let socket = tmux.split(',').next().unwrap_or("");
        let query = |args: &[&str]| {
            Command::new("tmux")
                .args(["-S", socket])
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        let environment = query(&["show-environment", "-t", pane]);
        if client_tty.is_none() {
            client_tty = query(&["display-message", "-p", "-t", pane, "#{client_tty}"])
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
        }
        if let Some(environment) = environment {
            for line in environment.lines() {
                if let Some((key, value)) = line.split_once('=') {
                    if matches!(key, "GRAFFITTY_SOCKET" | "GRAFFITTY_TOKEN") {
                        env.insert(key.into(), value.into());
                    }
                } else if let Some(key) = line.strip_prefix('-') {
                    if matches!(key, "GRAFFITTY_SOCKET" | "GRAFFITTY_TOKEN") {
                        env.remove(key);
                    }
                }
            }
        }
    }
    let context = env
        .get("GRAFFITTY_SOCKET")
        .zip(env.get("GRAFFITTY_TOKEN"))
        .filter(|(socket, token)| !socket.is_empty() && !token.is_empty());
    let Some((socket, token)) = context else {
        // Standalone Neovim/tmux still navigate internally and stop at the edge.
        if params.get("direction").is_some() && options.target.is_none() {
            return json!({"result":{"outcome":"edge"}});
        }
        return super::error("missing_context", "Run gft pane select inside a Graffitty workspace");
    };
    if let Some(tty) = client_tty {
        params["client_tty"] = json!(tty);
    }
    // Navigation belongs to the terminal context, not any inherited agent ID.
    super::call_context(
        "navigator.focus",
        params,
        Duration::from_secs(2),
        Some((socket.clone(), token.clone())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(side: Option<&str>, left: bool, target: Option<&str>) -> Result<Value, String> {
        SelectPane {
            side: side.map(Into::into), left, down: false, up: false, right: false,
            target: target.map(Into::into), client_tty: None,
        }.params()
    }

    #[test]
    fn side_and_its_short_flags_make_the_same_request() {
        assert_eq!(select(Some("left"), false, None).unwrap(), json!({"direction": "left"}));
        assert_eq!(select(None, true, None).unwrap(), json!({"direction": "left"}));
        assert_eq!(select(Some("above"), false, None).unwrap(), json!({"direction": "up"}));
        assert_eq!(select(Some("below:t3"), false, None).unwrap(), json!({"direction": "down", "target": "t3"}));
        assert_eq!(select(Some("right::2.1"), false, None).unwrap(), json!({"direction": "right", "target": ":2.1"}));
        assert_eq!(select(Some("right"), false, Some("t3")).unwrap(), json!({"direction": "right", "target": "t3"}));
        assert!(select(Some("up"), false, None).is_err(), "sides are named as everywhere else");
        assert!(select(Some("left"), true, None).is_err());
        assert!(select(Some("left:t3"), false, Some("t4")).is_err());
    }
}
