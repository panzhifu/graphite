//! Node and group creation paths shared by the canvas and menus.

mod group;
mod nodes;

pub(crate) use nodes::{EmptyClick, preview};

#[cfg(test)]
#[path = "creation/tests.rs"]
mod tests;
