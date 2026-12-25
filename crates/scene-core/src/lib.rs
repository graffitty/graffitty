//! Engine-independent scene motion, projection, and effect configuration.
//!
//! All distances and angles retain the source scene's units. Rendering engines
//! convert their transforms to [`Pose`] at their own boundary.

pub mod adaptive_projection;
#[cfg(test)]
mod flat_camera_parity_tests;
pub mod camera_motion;
pub mod checkpoint_camera;
pub mod color;
pub mod depth_blur;
pub mod dock_layout;
pub mod effects;
pub mod graph_geometry;
pub mod ownership;
pub mod graph_reveal;
pub mod graphics_plane;
pub mod return_lanes;
pub mod wire_gpu;
pub mod pose;
pub mod sheet_projection;
pub mod scatter_motion;
pub mod transition_arrival;
pub mod transition_fade;
pub mod typing_camera;
pub mod workspace_outline;
pub mod world_sheet;
pub mod world_follow;

pub use pose::Pose;

pub mod edge_pan;
pub mod fit_reflow;
pub mod inspection;
pub mod navigation;
pub mod main_detent;
pub mod main_follow;
pub mod page_transition;
pub mod pane_physics;
pub mod pane_zoom;
pub mod pane_stack;
pub mod pane_frame;
pub mod fling;
pub mod floating_buttons;
pub mod floating_profile;
pub mod mic_gesture;
pub mod launch;
pub mod mobile_menu;
pub mod scroll;
pub mod tab_strip;
pub mod touch;

// Re-export the shared math types so adapters cannot select a mismatched glam version.
pub use glam;
