//! The parts of the prebuilt Mission Control binary that its tests reach: the choice between
//! setup mode and normal mode, the setup-mode app and its installer wizard, and the restart into
//! normal mode, and the `import wordpress` command.

pub mod install;
pub mod restart;
pub mod setup;
pub mod wordpress_cli;
