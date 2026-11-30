use std::{path::PathBuf, process::Command};

const UUID: &str = "deadlocked-overlay@deadlocked.local";

pub fn available() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if !desktop
        .split(':')
        .any(|name| name.eq_ignore_ascii_case("gnome"))
    {
        return false;
    }
    Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "2",
            "--dest",
            "org.gnome.Shell",
            "--object-path",
            "/org/deadlocked/Overlay",
            "--method",
            "org.deadlocked.Overlay.GetVersion",
        ])
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && matches!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    "(uint32 1,)" | "(1,)"
                )
        })
}

/// Installs the bundled, versioned extension on an explicit command-line request.
pub fn install() -> Result<(), String> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or("HOME and XDG_DATA_HOME are unavailable")?;
    let destination = data_home.join("gnome-shell/extensions").join(UUID);
    std::fs::create_dir_all(&destination).map_err(|e| e.to_string())?;
    for (name, contents) in [
        (
            "metadata.json",
            include_str!("../../assets/gnome-overlay/metadata.json"),
        ),
        (
            "extension.js",
            include_str!("../../assets/gnome-overlay/extension.js"),
        ),
    ] {
        std::fs::write(destination.join(name), contents).map_err(|e| e.to_string())?;
    }
    // Preserve existing enabled extensions. Pass the GVariant as a single argument,
    // without evaluating any shell text returned by gsettings.
    let output = Command::new("gsettings")
        .args(["get", "org.gnome.shell", "enabled-extensions"])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let value = String::from_utf8_lossy(&output.stdout);
    let value = value.trim().trim_start_matches("@as ");
    if !value.contains(UUID) {
        let entries = value
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
            .ok_or("Unexpected enabled-extensions setting")?;
        let separator = if entries.trim().is_empty() { "" } else { ", " };
        let updated = format!("[{entries}{separator}'{UUID}']");
        let status = Command::new("gsettings")
            .args(["set", "org.gnome.shell", "enabled-extensions", &updated])
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("Could not enable the GNOME extension".into());
        }
    }
    println!("Installed Deadlocked Overlay to {}", destination.display());
    if available() {
        println!("The GNOME overlay extension is active.");
    } else {
        println!("Log out and back in to load the extension, then start Deadlocked normally.");
    }
    Ok(())
}
