//! Slicer module for LMA 3D printer management system.
//!
//! Contains STL validation, slicing logic, and configuration.

pub(crate) mod gcode_info;
#[allow(clippy::module_inception)]
pub(crate) mod slicer;
pub(crate) mod stl_validation;
