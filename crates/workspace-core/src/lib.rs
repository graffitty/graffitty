//! Engine-independent workspace layout, tiling and graph policy.
pub mod graph;
pub mod graph_history;
pub mod graph_visual;
mod graph_journal;
pub mod layout_ops;
pub mod motion;
pub mod navigation;
pub mod pane_id;
pub mod checkpoint;
pub mod checkpoint_choice;
pub mod checkpoint_preview;
pub mod closing;
pub mod state;
pub mod session;
pub mod slide_content;
pub mod status_strip;
pub mod tile_slide;
pub mod tiling;
