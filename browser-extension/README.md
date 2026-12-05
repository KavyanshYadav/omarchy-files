# Omarchy Files browser extension

Build a desktop release or install a build that includes Hydra and the browser host.

Register the native messaging host for your browser. From the repository root:

```sh
python3 packaging/install-browser-host.py --browser chromium --binary target/release/file-manager
```

For an installed `omarchy-files` on PATH, omit `--binary`. Run the command once per browser you use. Use `--help` for the supported browser names and a custom host manifest location.

- Chromium, Chrome, Brave, Edge, or Vivaldi. Open the browser's extensions page, turn on developer mode, choose **Load unpacked**, and select this directory.
- Firefox. Open `about:debugging#/runtime/this-firefox` and select this directory's `manifest.json` through **Load Temporary Add-on**. A temporary Firefox add-on must be loaded again after Firefox restarts. A persistent install requires a signed extension.

**Capture browser downloads** is on by default for new installations. Use the switch in the extension popup to turn it off or back on. When an eligible download starts, Files opens a desktop dialog showing the source, size, file name, and save folder. Edit the destination and click **Start download** to hand it to Hydra. **Use browser**, Esc, or closing the dialog resumes the browser transfer. Files needs a direct HTTP(S) link without query parameters and a known file size. The browser handles transfers that require its credentials.

Paste a link in the extension or right-click a link and choose **Download with Omarchy Files** to send a direct URL to the Downloads folder without an automatic capture prompt.

The popup reads the desktop's theme and Hydra queue through the native messaging host. It has no HTTP listener. **Open Files** takes you to the desktop Downloads tab. Closing the last Files window keeps its tray icon available on compatible desktops. Use **Quit Files** on the tray menu to exit the desktop; active Hydra transfers continue in the background.
