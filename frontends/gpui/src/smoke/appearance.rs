//! Follow an Appearance edit through world switches and the owner's OSC 11 reply.
use super::*;

pub(super) fn step(stage: &mut i32, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> Result<bool> {
    let Some(id) = ui.pane.filter(|id| ui.mirrors.contains_key(id)) else { return Ok(false) };
    let (color, alpha, label) = match *stage {
        0 => {
            ui.replay_appearance_edit(win, cx)?;
            *stage = 1;
            return Ok(false);
        }
        1 => ([0x12, 0x34, 0x56], 0.4, "edited"),
        2 if frame_contains(ui, "edited:1212/3434/5656") => {
            let next = if ui.world == framing::World::Flat2D { framing::World::Flat3D } else { framing::World::Flat2D };
            let config: toml::Table = "[terminal.background]\ncolor='#2071af'\nalpha=0.8".parse()?;
            ui.settings.settings.worlds.get_or_insert_default().insert(next.path().into(), config.into());
            win.dispatch_action(Box::new(next), cx);
            *stage += 1;
            return Ok(false);
        }
        3 => ([0x20, 0x71, 0xaf], 0.8, "overlay"),
        4 if frame_contains(ui, "overlay:2020/7171/afaf") => {
            let back = if ui.world == framing::World::Flat2D { framing::World::Flat3D } else { framing::World::Flat2D };
            win.dispatch_action(Box::new(back), cx);
            *stage += 1;
            return Ok(false);
        }
        5 => ([0x12, 0x34, 0x56], 0.4, "restored"),
        6 => return Ok(frame_contains(ui, "restored:1212/3434/5656")),
        _ => return Ok(false),
    };
    if ui.published_themes.get(&id).is_none_or(|theme| theme.background != color) {
        return Ok(false);
    }
    anyhow::ensure!(ui.background.alpha == Some(alpha), "Unexpected pane opacity");
    // The PTY must be raw before emitting the query, or the line editor can consume the reply.
    let command = format!(concat!(
        "python3 -c 'import os,tty,termios; s=termios.tcgetattr(0); tty.setraw(0); ",
        r#"os.write(1,b"\x1b]11;?\x07"); reply=os.read(0,128); termios.tcsetattr(0,termios.TCSANOW,s); "#,
        r#"print("{}"+":"+reply.split(b"rgb:")[-1][:14].decode())'"#, "\r",
    ), label);
    ui.connection.client.input(SessionId(id), command.as_bytes())?;
    *stage += 1;
    Ok(false)
}
