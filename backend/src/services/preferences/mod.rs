//! Preference rule evaluation and behavior-driven learning.

pub mod decision;
pub(crate) mod impact;
pub mod learning;

pub use decision::*;
pub use learning::*;
