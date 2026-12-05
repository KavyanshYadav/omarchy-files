#!/usr/bin/env python3
"""Register the Files native messaging host for one Linux browser."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import tempfile

HOST = "dev.filemanager.files"
BROWSERS = {
    "chromium": "chromium",
    "chrome": "google-chrome",
    "chrome-beta": "google-chrome-beta",
    "chrome-testing": "google-chrome-for-testing",
    "brave": "BraveSoftware/Brave-Browser",
    "edge": "microsoft-edge",
    "vivaldi": "vivaldi",
    "firefox": None,
}

def write_atomic(path, data, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".files-host-", dir=path.parent) as directory:
        staged = Path(directory) / path.name
        staged.write_text(data, encoding="utf-8")
        staged.chmod(mode)
        staged.replace(path)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser", choices=BROWSERS, default="chromium")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--native-host-dir", type=Path, help="Override the browser's native host manifest location.")
    args = parser.parse_args()
    found = args.binary or shutil.which("omarchy-files")
    if not found:
        parser.error("Install Omarchy Files or provide --binary.")
    binary = Path(found).resolve()
    if not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error("The Files binary must exist and be executable.")

    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    wrapper = (data / "omarchy-files/native/browser-host").resolve()
    root = Path(__file__).resolve().parent.parent
    extension = root / "browser-extension"
    manifest = json.loads((extension / "manifest.json").read_text(encoding="utf-8"))
    native = {
        "name": HOST,
        "description": "Omarchy Files download manager",
        "path": str(wrapper),
        "type": "stdio",
    }
    if args.browser == "firefox":
        native["allowed_extensions"] = [manifest["browser_specific_settings"]["gecko"]["id"]]
        host_directory = Path.home() / ".mozilla/native-messaging-hosts"
    else:
        digest = hashlib.sha256(base64.b64decode(manifest["key"])).hexdigest()[:32]
        extension_id = "".join(chr(ord("a") + int(digit, 16)) for digit in digest)
        native["allowed_origins"] = [f"chrome-extension://{extension_id}/"]
        host_directory = config / BROWSERS[args.browser] / "NativeMessagingHosts"

    path = (args.native_host_dir or host_directory) / f"{HOST}.json"
    write_atomic(wrapper, f'#!/bin/sh\nexec {shlex.quote(str(binary))} --browser-host "$@"\n', 0o755)
    write_atomic(path, json.dumps(native, indent=2) + "\n")
    print(f"Registered {path}")
    print(f"Extension source: {extension}")

if __name__ == "__main__":
    main()
