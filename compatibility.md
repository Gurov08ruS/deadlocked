# Operating Systems

## NixOS

Add `"input"` to your user's `extraGroups` in `configuration.nix`:

```nix
users.users.yourname = {
  isNormalUser = true;
  extraGroups = [ "wheel" "input" ];
};
```

Then rebuild and reboot:

```bash
sudo nixos-rebuild switch
sudo reboot
```

After reboot:

```bash
git clone https://github.com/avitran0/deadlocked
cd deadlocked
direnv allow
cargo run --release
```

Everything is configured in `flake.nix` and `nix/shell.nix`.

<br>

## Fedora Atomic

```bash
grep -E '^input:' /usr/lib/group | sudo tee -a /etc/group
sudo usermod -aG input "$USER"
```

> **Restart your machine (required)**

```bash
git clone --recursive https://github.com/avitran0/deadlocked
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

<br>
<br>

# Window Managers

## Wayland

The settings window uses native Wayland automatically when a Wayland display is available.
The overlay uses EGL/OpenGL and keeps the existing GPU rendering for player models and HUD elements.

To run the native Linux build of CS2 with SDL's Wayland backend, open **CS2 → Properties → General**
in Steam and set **Launch Options** to the following value.

```text
SDL_VIDEO_DRIVER=wayland %command%
```

With Deadlocked running in Wayland mode, both the game window and the overlay can run without XWayland.

On compositors exposing `zwlr_layer_shell_v1`, including KDE Plasma, Sway, Hyprland and niri,
the overlay covers one output and passes mouse and keyboard input to the game.
Use fullscreen or borderless fullscreen CS2 on that output. Windowed-game tracking requires
compositor-specific window geometry and is currently implemented by the GNOME extension.

The compositor chooses the output by default. Select a particular connector with
`DEADLOCKED_OVERLAY_OUTPUT=DP-1 ./deadlocked`, using the name reported by `wayland-info`.
The frame rate is limited by both the configured FPS and compositor frame callbacks.
The overlay clears when SDL reports that CS2 lost keyboard focus, and pauses GPU rendering
until focus returns. Hitmarker audio continues independently of overlay presentation.

### GNOME 50

Install and enable the extension bundled in the binary once:

```bash
./deadlocked --install-gnome-extension
```

The installer preserves your existing enabled extensions. If GNOME has not loaded the extension
yet, log out and back in. Start Deadlocked normally after that. Installation of an updated
extension also requires a new session to load the new code.

The extension follows the CS2 window, including windowed games, and hides the overlay when
CS2 loses focus, the overview opens or the session locks. It manages window geometry and
stacking through GNOME Shell. Rendering stays in Deadlocked and uses the normal Wayland
GPU presentation path. The bundled extension targets GNOME Shell 50.

If neither layer-shell nor the GNOME extension is available, the application reports an overlay
error in Application settings and keeps the settings window open. Use Retry overlay after
enabling the extension. Compositors without either mechanism require an additional adapter.

For an overlay on another Wayland server, set `DEADLOCKED_OVERLAY_DISPLAY` to its socket
name or absolute path. The settings window continues using the current session's display.

### X11 compatibility

X11 sessions retain the existing overlay. `./deadlocked --x11` selects that backend explicitly.
Use `./deadlocked --wayland` to require a native Wayland settings window.

## Hyprland

The following window rules apply to the X11 compatibility backend.

The setup script automatically adds the required `no_blur` window rule for users running the Lua configuration format.

```lua
hl.window_rule({
	match = {
		title = "^(deadlocked_overlay)$",
	},
	no_blur = true,
})

```

If you're using the legacy .conf configuration (_Deprecated as of Hyprland 0.55, but still supported_) , add the following rule manually to `hyprland.conf`:

```conf
windowrule = no_blur 1, match:title ^(deadlocked_overlay)$
```
