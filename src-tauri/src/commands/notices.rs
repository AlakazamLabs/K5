//! The third-party notices file this app carries:
//! `resources/third-party-notices.txt`, listed in tauri.conf.json's
//! bundle.resources beside `resources/THIRD-PARTY-NOTICES.md`, so it lands
//! at `_up_/resources/third-party-notices.txt` in the app's resources
//! (macOS `Contents/Resources`, the Windows install folder, the Linux
//! packages' resource folder), byte-identical to the file beside the
//! release.
//! Settings, General reads it first; with none (a dev build, the hosted
//! web client) it asks the daemon for its embedded copy.

use tauri::Manager;

/// Where the bundle puts it under the resources: a `../` in a list entry
/// becomes `_up_/`.
pub const BUNDLED_PATH: &str = "_up_/resources/third-party-notices.txt";

/// The bundled list, or `None` when the app has no such file.
#[tauri::command]
pub fn third_party_notices_bundled(app: tauri::AppHandle) -> Option<String> {
    let path = app
        .path()
        .resolve(BUNDLED_PATH, tauri::path::BaseDirectory::Resource)
        .ok()?;
    std::fs::read_to_string(path).ok()
}
