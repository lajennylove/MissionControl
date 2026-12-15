//! The mapping from WordPress to Mission Control (plan section 3). `rules` is pure; the passes
//! that write to the database are `terms` and `meta` so far.

pub mod media;
pub mod meta;
pub mod rules;
pub mod terms;
