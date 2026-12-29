#![cfg(target_os = "windows")]

mod clipboard;
mod color_sampler;
mod destination_list;
mod dialog;
mod direct_manipulation;
mod direct_write;
#[cfg(not(feature = "wgpu-renderer"))]
mod directx_atlas;
mod directx_devices;
#[cfg(not(feature = "wgpu-renderer"))]
mod directx_renderer;
mod dispatcher;
mod display;
pub mod e2e;
mod events;
mod keyboard;
mod platform;
mod system_notifications;
mod system_settings;
mod wheel;
mod util;
mod vsync;
mod window;
#[cfg(feature = "wgpu-renderer")]
mod wgpu_window;
mod wrapper;

pub(crate) use clipboard::*;
pub(crate) use destination_list::*;
pub(crate) use direct_write::*;
#[cfg(not(feature = "wgpu-renderer"))]
pub(crate) use directx_atlas::*;
pub(crate) use directx_devices::*;
#[cfg(not(feature = "wgpu-renderer"))]
pub(crate) use directx_renderer::*;
pub(crate) use dispatcher::*;
pub(crate) use display::*;
pub(crate) use events::*;
pub(crate) use keyboard::*;
pub(crate) use platform::*;
pub(crate) use system_notifications::*;
pub(crate) use system_settings::*;
pub(crate) use util::*;
pub(crate) use vsync::*;
pub(crate) use window::*;
pub(crate) use wrapper::*;

pub use directx_devices::graphics_drivers;
pub use platform::WindowsPlatform;

pub(crate) use windows::Win32::Foundation::HWND;
