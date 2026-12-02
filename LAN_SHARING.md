# Local network sharing

Select **Settings** at the bottom of the sidebar, or use **Share** in the file toolbar. The page shows the current file tab's folder. Choose a session length, then start **Web** or **VLC / SFTP**. Only one mode runs at a time. Both are read-only and require a folder inside your home directory.

- **Web, TCP 38465.** Scan the QR code in your phone's camera and sign in with username `files` and the displayed password. The browser supports image previews, downloads, and video playback for compatible formats. The session uses a self-signed HTTPS certificate. Compare the certificate fingerprint with the one shown in Files before accepting it. Hidden files may be accessible to an authenticated user who knows their paths.
- **VLC / SFTP, TCP 38466.** Add an SFTP server in your client's network browser. Enter the address and port shown in Files, use username `files`, and enter the sharing password. Compare the SSH fingerprint on first connection. The server keeps the same SSH identity across sessions. VLC plays the original media file.

Use **Save password** to reuse the same password across launches and both modes. **Use generated passwords** removes the saved password and restores automatic generation. Stop an active session before changing the password. The saved password is stored as a private local file with user-only permissions, outside the share's visible filesystem. Each session ends when its timer expires, you stop it, or you close Files.

If UFW blocks the phone, set `PHONE_IP` to the phone’s LAN address and `LAN_INTERFACE` to your network interface. To allow SFTP, run the following command.

```bash
sudo ufw allow in on "$LAN_INTERFACE" from "$PHONE_IP" to any port 38466 proto tcp
```

The optional sharing helpers are File Browser Quantum and rclone. `packaging/install-lan-helper.sh` installs pinned releases with SHA-256 checks in `~/.local/libexec/omarchy-files`. The app also uses bubblewrap, OpenSSL, qrencode, and ssh-keygen.
