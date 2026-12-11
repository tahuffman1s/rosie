//! Drawing, text, layout, widgets and the refresh planner. Owned by the UI workstream.
//! Design language: docs/streams/B-design.md (constants in `theme`).
pub use rosie_platform::{Frame, Rect, Refresh, Waveform};

pub mod canvas;
pub mod gesture;
pub mod icons;
pub mod pointer;
pub mod refresh;
pub mod svg;
pub mod text;
pub mod theme;
pub mod widget;
