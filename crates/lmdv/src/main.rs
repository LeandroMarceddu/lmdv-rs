#![cfg_attr(windows, windows_subsystem = "windows")]

//! lmdv — the native Markdown viewer/editor binary.

fn main() {
    // Windows: the window/taskbar icon comes from the same 512 px PNG as the
    // Linux/shortcut icon. Rune reads it before the first window; the .ico
    // resource embedded by build.rs covers Explorer and shortcuts.
    #[cfg(windows)]
    if let Err(error) = rune::set_app_icon(include_bytes!("../../../assets/lmdv-512.png").to_vec()) {
        eprintln!("lmdv: could not set the window icon: {error}");
    }

    let cwd = std::env::current_dir().unwrap_or_default();
    // Rune consumes its own `--snap`/`--tree`/`--scene`/`--size`/... flags and
    // leaves the app's arguments in `extra_args`. Only those are the original
    // CLI grammar; parsing `std::env::args()` directly would turn Rune's flags
    // into a launch path.
    let args = std::iter::once("lmdv".to_owned()).chain(rune::extra_args().iter().cloned());
    let launch = lmdv_io::parse_args(args, cwd);
    lmdv_app::run(launch);
}

#[cfg(test)]
mod tests {
    /// Rune ignores layer clips/fades unless `layer-effects` is compiled in:
    /// without it scrolled articles paint over the header and images from
    /// other layers ghost through menus, dialogs and the sidebar.
    #[test]
    fn rune_layer_effects_feature_is_enabled() {
        let manifest = include_str!("../../../Cargo.toml");
        assert!(
            manifest.contains("\"layer-effects\""),
            "the workspace rune dependency must enable layer-effects for clipped and faded layers"
        );
    }
}
