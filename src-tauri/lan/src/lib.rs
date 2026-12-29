//! Private mod archives and immutable profile revisions for Gale.
//! No Tauri or live Gale state here. The desktop app and CLI use the same API.
#![forbid(unsafe_code)]

mod archive;
mod configs;
pub mod gale;
mod model;
pub mod peer;
mod profiles;
mod store;

pub use configs::{
    ConfigFile, MAX_CONFIG_BYTES, MAX_CONFIG_FILES, MAX_CONFIG_TOTAL, config_path_allowed,
};
pub use model::*;
pub use store::Repository;
