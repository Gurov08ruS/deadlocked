#!/usr/bin/env python3
"""Check real overlay compositing in a separate GNOME session with XWayland disabled."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import zipfile


root = Path(__file__).resolve().parent.parent
env = dict(os.environ)
env.setdefault("CARGO_BUILD_JOBS", "1")
env.setdefault("CARGO_PROFILE_DEV_DEBUG", "0")
env.setdefault("CARGO_PROFILE_TEST_DEBUG", "0")
env.setdefault("CARGO_INCREMENTAL", "0")
build = subprocess.run(
    ["cargo", "test", "--locked", "--offline", "-p", "deadlocked", "--no-run", "--message-format=json"],
    cwd=root, env=env, text=True, stdout=subprocess.PIPE, check=True,
)
artifacts = [json.loads(line) for line in build.stdout.splitlines()]
binary = next(
    artifact["executable"] for artifact in artifacts
    if artifact.get("reason") == "compiler-artifact"
    and artifact.get("target", {}).get("name") == "deadlocked"
    and artifact.get("executable")
)
with tempfile.TemporaryDirectory(prefix="deadlocked-gnome-") as temporary:
    directory = Path(temporary)
    runtime = directory / "runtime"
    runtime.mkdir(mode=0o700)
    env.update(XDG_RUNTIME_DIR=str(runtime), LIBGL_ALWAYS_SOFTWARE="1", LP_NUM_THREADS="1",
               GDK_BACKEND="wayland", XDG_CURRENT_DESKTOP="GNOME", DEADLOCKED_TEST_BINARY=binary)
    wrapper = directory / "gnome-no-x11.sh"
    wrapper.write_text('#!/bin/sh\nexec "$@" --no-x11\n')
    wrapper.chmod(0o700)
    archive_path = directory / "overlay.zip"
    with zipfile.ZipFile(archive_path, "w") as archive:
        for name in ("metadata.json", "extension.js"):
            archive.write(root / "cheat/assets/gnome-overlay" / name, name)
    subprocess.run(
        ["dbus-run-session", "--", "gnome-shell-test-tool", "--headless", "--disable-animations",
         "--extra-filter", "org.deadlocked.Overlay", "--wrap", str(wrapper),
         "--extension", str(archive_path), str(root / "tools/gnome_overlay_test.js")],
        cwd=root, env=env, timeout=60, check=True,
    )
