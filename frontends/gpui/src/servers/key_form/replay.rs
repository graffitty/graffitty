use super::*;

struct Host(Option<KeyForm>);

impl KeyFormHost for Host {
    fn key_form(&mut self) -> Option<&mut KeyForm> {
        self.0.as_mut()
    }
    fn close_key_form(&mut self, _: &mut Context<Self>) {
        self.0 = None;
    }
    fn form_label(&self, source: &str, _: &App) -> String {
        source.to_owned()
    }
}

#[derive(Default)]
pub(crate) struct Trial {
    round: usize,
    pending: Option<(Entity<Host>, std::rc::Weak<Cell<Bounds<Pixels>>>)>,
}

impl Trial {
    pub(crate) fn step(&mut self, cx: &mut Context<Desktop>) -> anyhow::Result<bool> {
        if let Some((host, old)) = &self.pending {
            if old.strong_count() > usize::from(self.round >= 2) {
                return Ok(false);
            }
            let form = host
                .read(cx)
                .0
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Completed dictation save discarded the newer draft (round {})", self.round))?;
            anyhow::ensure!(
                form.key.text == "replacement" && form.message.is_none() && !form.saving
            );
            self.round += 1;
            self.pending = None;
            if self.round == 3 {
                return Ok(true);
            }
        }
        let host = cx.new(|_| Host(Some(KeyForm::new(false))));
        let failure = self.round == 1;
        let old = host.update(cx, |host, cx| -> anyhow::Result<_> {
            let form = host.0.as_mut().unwrap();
            form.key = Field::new("original".into());
            let old = Rc::downgrade(&form.bounds);
            let (release, wait) = std::sync::mpsc::channel();
            save_with(host, false, cx, move |_, _, draft| {
                anyhow::ensure!(draft == "original");
                wait.recv_timeout(std::time::Duration::from_secs(5))?;
                anyhow::ensure!(!failure, "Fixture storage error");
                Ok(())
            });
            anyhow::ensure!(host.0.as_ref().unwrap().saving);
            if self.round < 2 {
                key(host, &Keystroke::parse("escape")?, graffitty_client_core::input::KeyAction::Press, false, cx);
                anyhow::ensure!(host.0.is_none());
                host.0 = Some(KeyForm::new(false));
            }
            host.0.as_mut().unwrap().key = Field::new("replacement".into());
            release.send(())?;
            Ok(old)
        })?;
        self.pending = Some((host, old));
        Ok(false)
    }
}
