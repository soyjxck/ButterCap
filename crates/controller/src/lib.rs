//! State shared by the desktop controller and its independent verification tools.
mod addon;
mod elevation;
mod inject;
mod launch;
mod loader;
mod owned;
mod package;
mod profiles;
mod protection;
mod proxy;
mod rate;

pub use addon::{AddonStatus, GameAddon};
pub use inject::inject as inject_dxgi;
pub use launch::{
    GameImage, LAYER_DLL, LAYER_JSON, LAYER_MANIFEST, LAYER_NAME, LaunchMode, check_standard_user,
    layer_dir,
};
pub use package::WINDOWS_FILES;
pub use profiles::{Book, Profile, resolve_local_path, same_path};
pub use protection::{ProtectionWarning, check_game, check_game_files};
pub use proxy::{DxgiProxyState, ProxyRemoval};
pub use rate::{MAX, MIN, format_rate, parse_rate, period_ms};

#[cfg(test)]
fn test_dir(case: &str) -> std::path::PathBuf {
    let token = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let folder = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("cases/{case}-{token}"));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}
