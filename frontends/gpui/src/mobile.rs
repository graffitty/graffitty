//! The iOS and Android remote client.
//!
//! Phones cannot run the session server, so the app opens on the server
//! list, as the Graffitty client does (`servers::home`). Each connected
//! server opens the ordinary desktop window above it. Touch controls and
//! in-app menus are always on.
use super::*;

#[cfg(target_os = "android")]
mod keyboard_editor;

/// Android's library entry point (NativeActivity loads `libgraffitty_gpui.so`).
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: gpui_mobile::android::graffitty::android_activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("graffitty")
            // `log_err` outside `crates/` has no target; name the source line.
            .format(|f, record| match (record.target(), record.file(), record.line()) {
                ("", Some(file), Some(line)) => write!(f, "{file}:{line}: {}", record.args()),
                _ => write!(f, "{}: {}", record.module_path().unwrap_or_default(), record.args()),
            }),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}\n{}", std::backtrace::Backtrace::force_capture())));
    // Configuration and state live in the app's private storage.
    if let Some(home) = app.internal_data_path() {
        graffitty_protocol::set_android_home(home);
    }
    forward_stderr();
    gpui_mobile::android::jni::init_platform(&app);
    let exit_code = match std::panic::catch_unwind(run) {
        Ok(Err(error)) => {
            log::error!("Graffitty failed: {error:#}");
            1
        }
        Ok(Ok(())) => 0,
        // The hook logged the panic and backtrace.
        Err(_) => 1,
    };
    // GPUI keeps this activity for the process's life; a later launch in
    // the same process would poll it from another thread and panic. Ending
    // here makes Android start the next launch afresh. Exit non-zero on
    // panic/error so Android exit-info distinguishes crashes from Destroy.
    // `process::exit` would first destroy C++ globals that Android's drawing
    // threads still wait on, and Android would report the abort as a crash.
    // SAFETY: ends the process at once; nothing here is left to flush.
    unsafe { libc::_exit(exit_code) }
}

/// Android drops a native app's stdout and stderr; send their lines (mod
/// errors, `eprintln!` diagnostics) to logcat instead.
#[cfg(target_os = "android")]
fn forward_stderr() {
    use std::io::BufRead as _;
    use std::os::fd::FromRawFd as _;
    let mut fds = [0; 2];
    // SAFETY: `pipe` fills both descriptors; dup2 points stdout and stderr at
    // its write end, and the reader thread owns the read end.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(fds[1], libc::STDOUT_FILENO);
        libc::dup2(fds[1], libc::STDERR_FILENO);
        libc::close(fds[1]);
    }
    let reader = std::io::BufReader::new(unsafe { std::fs::File::from_raw_fd(fds[0]) });
    std::thread::Builder::new()
        .name("stderr".into())
        .spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                log::info!(target: "stderr", "{line}");
            }
        })
        .ok();
}

/// GPUI's log on iOS goes to the console (Xcode, `simctl launch --console`).
#[cfg(target_os = "ios")]
struct ConsoleLog;

#[cfg(target_os = "ios")]
impl log::Log for ConsoleLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("{} {}: {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

/// Starts the persistent stderr tee to `graffitty-gpui.log` once per process.
fn start_app_log() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(crate::app_log::start);
}

pub(crate) fn run() -> Result<()> {
    #[cfg(target_os = "ios")]
    if log::set_logger(&ConsoleLog).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    commands::init_mobile_dirs()?;
    start_app_log();
    let (settings, config_file, remembered_file) = commands::configuration()?;
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    framing::configure_world_folders(&settings)?;
    let (frame_interval, inactive_frame_interval) =
        frame_limit::intervals(settings.settings.window.as_ref());
    #[cfg(target_os = "ios")]
    gpui_mobile::ios::ffi::set_frame_intervals(Some(frame_interval), Some(inactive_frame_interval));
    #[cfg(target_os = "android")]
    gpui_mobile::android::window::set_frame_intervals(Some(frame_interval), Some(inactive_frame_interval));
    let launch = move |cx: &mut App| {
        server_fonts::add_bundled(cx);
        let choice = settings.settings.language.clone().unwrap_or_else(|| "auto".into());
        if let Some(graffitty_client_config::config::UiScale::Fixed(scale)) =
            settings.settings.window.as_ref().and_then(|w| w.ui_scale)
        {
            cx.set_global(gpui::FixedUiScale(scale as f32));
        }
        cx.set_global(checkpoints::configured::ConfiguredMenus(settings.menu.clone().unwrap_or_default()));
        cx.set_global(commands::ShellBindings(settings.bindings.clone()));
        cx.set_global(remembered_file);
        // Phones have no native menu bar or context menus.
        cx.set_global(context_menu::InAppMenus);
        agent_sounds::install(settings.settings.sounds.clone().unwrap_or_default(), &config_file, cx);
        framing::install_main_view_size(cx);
        language::register(choice.clone(), cx);
        checkpoints::install(&choice, cx);
        // Closing the app must not lose a view moved just before.
        cx.on_app_quit(|cx| {
            for window in cx.windows() {
                view_state::flush(window, cx);
            }
            async {}
        })
        .detach();
        #[cfg(target_os = "android")]
        keyboard_editor::install(cx);
        // GPU scratch exists even when Android retained ink is disabled.
        #[cfg(target_os = "android")]
        gpui_mobile::android::graffitty::on_surface_released(|| {
            #[cfg(retained_ink)]
            crate::terminal_cache::release_for_surface_loss();
            crate::flat_world::clear_wgpu_cache();
            crate::dock_slide::clear_wgpu_cache();
            crate::session_transition::clear_wgpu_cache();
            crate::effects::clear_wgpu_cache();
            crate::graph::clear_wgpu_cache();
        });
        cx.on_memory_warning(|_| {
            #[cfg(retained_ink)]
            crate::terminal_cache::release_for_memory_warning();
            crate::flat_world::clear_wgpu_targets();
            crate::dock_slide::clear_wgpu_targets();
            crate::session_transition::clear_wgpu_targets();
            crate::effects::clear_wgpu_targets();
            crate::graph::clear_wgpu_targets();
        }).detach();
        let options = WindowOptions {
            titlebar: None,
            // iOS enforces `max_fps` in `IosFramePacer` + `CADisplayLink` via
            // `set_frame_intervals` above; keep `frame_interval` unset here so
            // GPUI's generic `Window::FramePacer` only enforces inactive,
            // low-power, and thermal caps without double-filtering active FPS.
            #[cfg(not(target_os = "ios"))]
            frame_interval: Some(frame_interval),
            inactive_frame_interval: Some(inactive_frame_interval),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| cx.new(|cx| servers::Chooser::home(settings, window, cx)));
        if let Err(error) = opened {
            eprintln!("Could not open the server list: {error:#}");
        }
        #[cfg(target_os = "android")]
        gpui_mobile::android::window::set_frame_intervals(Some(frame_interval), Some(inactive_frame_interval));
        cx.activate(true);
        #[cfg(all(target_os = "android", feature = "e2e"))]
        crate::e2e::serve(cx);
    };
    #[cfg(target_os = "android")]
    application().with_assets(dock::Icons).run(launch);
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" { fn graffitty_ios_main(); }
        gpui_mobile::ios::ffi::gpui_ios_initialize();
        let _application = application().with_assets(dock::Icons).run_embedded(launch);
        // UIKit invokes the launch closure from its application delegate.
        unsafe { graffitty_ios_main() };
    }
    Ok(())
}
