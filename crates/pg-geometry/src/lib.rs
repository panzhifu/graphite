//! Pure geometry primitives shared by the model, spatial index and renderer.
//!
//! All numeric values are fixed point so that documents, events and undo
//! history are byte-for-byte reproducible across machines.

pub mod arrange;
pub mod camera;
pub mod collision;
pub mod fixed;
pub mod point;
pub mod rect;
pub mod size;
pub mod transform;
pub mod vector;

pub use arrange::Arrangement;
pub use camera::{Camera, DEFAULT_SCALE, MAX_SCALE, MIN_SCALE};
pub use collision::separation;
pub use fixed::{FIXED_SCALE, Fixed};
pub use point::Point2D;
pub use rect::Rect;
pub use size::Size2D;
pub use transform::Transform2D;
pub use vector::Vector2D;
