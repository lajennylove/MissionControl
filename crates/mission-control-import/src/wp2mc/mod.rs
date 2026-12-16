//! The mapping from WordPress to Mission Control (plan section 3). `rules` is pure; the passes
//! that write to the database are `terms`, `meta` and `users` so far.

pub mod fetch;
pub mod media;
pub mod meta;
pub mod posts;
pub mod report;
pub mod rewrite;
pub mod rules;
pub mod run;
pub mod terms;
pub mod users;
