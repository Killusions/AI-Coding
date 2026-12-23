use crate::App;

/// Prefer live health over the initial `/api/info` result after a sidecar upgrade.
pub(super) fn own_server_version(app: &App) -> Option<String> {
    let non_empty = |s: &str| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };
    let health = crate::servers::health::get(&opencode_kit::servers::ServerKey::sidecar());
    if let Some(ver) = opencode_servers::health::version(health.as_ref()).and_then(non_empty) {
        return Some(ver);
    }
    if let Some(ver) = app
        .plugins
        .shared
        .facts
        .server_version
        .as_deref()
        .and_then(non_empty)
    {
        return Some(ver);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::servers::sidecar::managed() {
        return crate::servers::sidecar::cached_cli_version();
    }
    None
}
