//! Exercise fetch cancellation and window release with deliberately delayed cache I/O.
use super::*;
use std::sync::mpsc;

pub(crate) struct Trial {
    directory: tempfile::TempDir,
    second: Option<WindowHandle<Desktop>>,
    child: Option<EntityId>,
    first: FontHash,
    shared: FontHash,
    length: u64,
    refresh: CacheRefresh,
    first_refresh: Option<Instant>,
    stage: usize,
    release: Vec<Option<mpsc::Sender<()>>>,
    started: Instant,
}

impl Trial {
    pub(crate) fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let cache = FontCache::new(directory.path().into());
        // A valid face with a distinct file digest must go through the cache.
        let mut bytes = BUNDLED_FONTS[0].to_vec();
        bytes.extend_from_slice(&[0; 4]);
        let length = bytes.len() as u64;
        let first = FontHash::of(&bytes);
        cache.begin(&first, length, false)?;
        cache.append(&first, length, 0, &bytes)?;
        *bytes.last_mut().unwrap() = 1;
        let shared = FontHash::of(&bytes);
        cache.begin(&shared, length, false)?;
        cache.append(&shared, length, 0, &bytes)?;
        Ok(Self {
            directory,
            second: None,
            child: None,
            first,
            shared,
            length,
            refresh: Default::default(),
            first_refresh: None,
            stage: 0,
            release: vec![],
            started: Instant::now(),
        })
    }

    fn manifest(&self, hash: &FontHash) -> Value {
        let face = json!({"sha256":hash.as_str(),"bytes":self.length,"families":[],
            "features":{},"variations":{},"symbol_range":null});
        json!({"config":{}, "faces":vec![face;7]})
    }

    // Each fetch captures its own cache handle. All handles use the same files.
    fn delay_cache(&mut self, cx: &mut App) -> Result<()> {
        let cache = Arc::new(Mutex::new(FontCache::new(self.directory.path().into())));
        cx.default_global::<Store>().cache = Some(cache.clone());
        let (release, wait) = mpsc::channel();
        let (locked, ready) = mpsc::channel();
        std::thread::spawn(move || {
            let _guard = cache.lock().unwrap();
            if locked.send(()).is_ok() {
                let _ = wait.recv_timeout(Duration::from_secs(20));
            }
        });
        ready.recv_timeout(Duration::from_secs(2))?;
        self.release.push(Some(release));
        Ok(())
    }

    pub(crate) fn step(&mut self, ui: &mut Desktop, cx: &mut Context<Desktop>) -> Result<bool> {
        anyhow::ensure!(
            self.started.elapsed() < Duration::from_secs(18),
            "Font ownership replay stalled at {}",
            self.stage
        );
        let parent = cx.entity_id();
        match self.stage {
            0 if ui.workspace_topology_ready => self.second = Some(ui.new_window(None, cx)?),
            1 => {
                let second = self.second.unwrap();
                if !second.read(cx)?.workspace_topology_ready {
                    return Ok(false);
                }
                self.delay_cache(cx)?;
                let manifest = self.manifest(&self.first);
                self.child = Some(second.update(cx, |child, _, cx| {
                    child.server_fonts(&manifest, cx);
                    cx.entity_id()
                })?);
            }
            2 => {
                let child = self.child.unwrap();
                if !cx
                    .global::<Store>()
                    .downloads
                    .get(&self.first)
                    .is_some_and(|o| o.0 == child)
                {
                    return Ok(false);
                }
                self.delay_cache(cx)?;
                let manifest = self.manifest(&self.shared);
                self.second
                    .unwrap()
                    .update(cx, |child, _, cx| child.server_fonts(&manifest, cx))?;
            }
            3 => {
                let store = cx.global::<Store>();
                let child = self.child.unwrap();
                if store.downloads.get(&self.shared)
                    != Some(&(child, store.jobs[&child].generation))
                {
                    return Ok(false);
                }
                self.delay_cache(cx)?;
                ui.server_fonts(&self.manifest(&self.shared), cx);
                self.release[0].take();
            }
            4 => {
                let store = cx.global::<Store>();
                if store.downloads.contains_key(&self.first) {
                    return Ok(false);
                }
                let child = self.child.unwrap();
                anyhow::ensure!(
                    store.downloads.get(&self.shared)
                        == Some(&(child, store.jobs[&child].generation)),
                    "Stale completion released the replacement download"
                );
                anyhow::ensure!(store.jobs[&parent].running && clear(cx).is_err());
                self.second
                    .unwrap()
                    .update(cx, |_, window, _| window.remove_window())?;
            }
            5 => {
                let child = self.child.unwrap();
                let store = cx.global::<Store>();
                if store.jobs.contains_key(&child) {
                    return Ok(false);
                }
                anyhow::ensure!(
                    store
                        .downloads
                        .get(&self.shared)
                        .is_some_and(|o| o.0 == child),
                    "Closing the window released its lock before pending file work finished"
                );
                self.release[1].take();
            }
            6 => {
                let store = cx.global::<Store>();
                if store.downloads.get(&self.shared)
                    != Some(&(parent, store.jobs[&parent].generation))
                {
                    return Ok(false);
                }
                anyhow::ensure!(
                    clear(cx).is_err(),
                    "Cache clear interrupted the surviving window"
                );
                let cache = cx.global::<Store>().cache.as_ref().unwrap().clone();
                let started = Instant::now();
                let reading = status(cx);
                anyhow::ensure!(
                    reading.downloading && cache.try_lock().is_err(),
                    "Reading font status waited for the cache worker ({:?})",
                    started.elapsed()
                );
                let first = self.first_refresh.is_none();
                if first {
                    self.first_refresh = Some(Instant::now());
                }
                let timers = (0..120)
                    .filter(|_| self.refresh.update(reading.downloading, cx))
                    .count();
                if first {
                    anyhow::ensure!(
                        timers == 1,
                        "120 Settings updates started {timers} refresh timers"
                    );
                    return Ok(false);
                }
                if timers == 0 {
                    return Ok(false);
                }
                anyhow::ensure!(
                    timers == 1 && self.first_refresh.unwrap().elapsed() >= Duration::from_secs(1)
                );
                self.release[2].take();
            }
            7 => {
                let store = cx.global::<Store>();
                if !store.jobs[&parent].complete {
                    return Ok(false);
                }
                anyhow::ensure!(
                    !store.jobs.contains_key(&self.child.unwrap()) && store.downloads.is_empty()
                );
                let cache = FontCache::new(self.directory.path().into());
                anyhow::ensure!(FontCache::digest(&cache.path(&self.shared))? == self.shared);
                anyhow::ensure!(
                    !self.refresh.update(status(cx).downloading, cx)
                        && self.refresh.0.borrow().is_none()
                );
                anyhow::ensure!(
                    clear(cx).is_ok(),
                    "Completed download still blocks cache clear"
                );
                return Ok(true);
            }
            _ => return Ok(false),
        }
        self.stage += 1;
        Ok(false)
    }
}
