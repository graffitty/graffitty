//! Hooks that an older Graffitty wrote into an agent's own settings. Updating
//! the app does not change them, so the app offers to, once per run.
use super::*;

const AGENTS: [(&str, &str); 2] = [("claude", "Claude Code"), ("codex", "Codex")];

fn integrate(agent: &str, action: &str) -> Result<std::process::Output> {
    Ok(graffitty_platform::spawn::quiet_command(cli_binary()?).args(["integrate", "agent", agent, action]).output()?)
}

impl Desktop {
    /// Looks once per run, in the background, at this computer's settings.
    pub(super) fn check_agent_hooks(&mut self, cx: &mut Context<Self>) {
        static CHECKED: std::sync::Once = std::sync::Once::new();
        if cfg!(any(target_os = "ios", target_os = "android")) || self.connection.client.is_remote() || CHECKED.is_completed() {
            return;
        }
        CHECKED.call_once(|| {});
        cx.spawn(async move |ui, cx| {
            let old: Vec<_> = cx.background_spawn(async {
                AGENTS.into_iter()
                    .filter(|(agent, _)| integrate(agent, "--status").is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains(": outdated command")))
                    .map(|(_, name)| name).collect()
            }).await;
            if !old.is_empty() {
                let _ = ui.update(cx, |ui, cx| { ui.old_hooks_notice(old, cx); cx.notify(); });
            }
        }).detach();
    }

    pub(super) fn update_agent_hooks(&mut self, names: Vec<&'static str>, cx: &mut Context<Self>) {
        cx.spawn(async move |ui, cx| {
            let failed = cx.background_spawn(async move {
                AGENTS.into_iter().filter(|(_, name)| names.contains(name)).find_map(|(agent, _)| match integrate(agent, "--apply") {
                    Ok(output) if output.status.success() => None,
                    Ok(output) => Some(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
                    Err(error) => Some(error.to_string()),
                })
            }).await;
            let _ = ui.update(cx, |ui, cx| {
                match failed {
                    None => ui.post_notice(notifications::Level::Success, "Agent setup updated", notifications::NoticeBody::key("Restart running agents to use it."), 8., None, cx),
                    Some(reason) => ui.post_notice(notifications::Level::Error, "Could not update the agent setup", reason, 12., None, cx),
                }
                cx.notify();
            });
        }).detach();
    }
}
