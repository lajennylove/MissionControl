//! The bundled themes and plugins the binary ships, as one [`Bundle`]: the installer records them
//! as installed, and the app restores the ones the install is missing at start-up (see
//! `mission_control_core::bundle`, which holds the rules and the copy).

use mission_control_core::bundle::Bundle;

use super::{plugins, themes};

/// The bundled folders embedded in this binary.
pub fn embedded() -> Bundle {
    Bundle {
        themes: themes::BUNDLED_THEMES,
        plugins: plugins::BUNDLED_PLUGINS,
    }
}
