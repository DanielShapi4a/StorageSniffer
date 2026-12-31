fn main() {
    // Asks for administrator permission when the account has it: the fast scan needs it. Other
    // accounts can still start the app, and get the slower scan.
    let windows = tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("the app's settings are valid");
}
