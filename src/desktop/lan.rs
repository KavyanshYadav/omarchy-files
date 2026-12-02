//! Temporary, read-only LAN servers in filesystem namespaces.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream, UdpSocket},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub const SHARE_PORT: u16 = 38465;
pub const SFTP_PORT: u16 = 38466;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Web,
    Sftp,
}

pub enum Scope<'a> {
    Folder,
    Selection(&'a [PathBuf]),
    Receive,
}

fn private_dir(home: &Path) -> PathBuf {
    home.join(".local/state/omarchy-files/sharing")
}

fn ensure_private_dir(home: &Path) -> io::Result<PathBuf> {
    let dir = private_dir(home);
    fs::create_dir_all(dir.parent().unwrap())?;
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(&dir)?;
    let canonical = dir.canonicalize()?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 || canonical != dir {
        return Err(io::Error::other(
            "Sharing state must be a private directory without symlinks.",
        ));
    }
    Ok(dir)
}

pub fn saved_password(home: &Path) -> io::Result<Option<String>> {
    let dir = ensure_private_dir(&home.canonicalize()?)?;
    match fs::read_to_string(dir.join("password")) {
        Ok(password) => {
            validate_password(&password)?;
            Ok(Some(password))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn validate_password(password: &str) -> io::Result<()> {
    if !(12..=72).contains(&password.len()) || !password.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(io::Error::other(
            "Use 12–72 printable ASCII characters without spaces.",
        ));
    }
    Ok(())
}

pub fn save_password(home: &Path, password: Option<&str>) -> io::Result<()> {
    let dir = ensure_private_dir(&home.canonicalize()?)?;
    let target = dir.join("password");
    let Some(password) = password else {
        return match fs::remove_file(target) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    };
    validate_password(password)?;
    let temporary = dir.join(format!(".password-{}", random_hex(12)?));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(password.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub struct Share {
    pub protocol: Protocol,
    pub root: PathBuf,
    pub selection_count: Option<usize>,
    pub receiving: bool,
    pub url: String,
    pub password: String,
    pub fingerprint: String,
    pub qr: PathBuf,
    child: Server,
    _temp: TempDir,
    _selection: Option<TempDir>,
    _inbox: Option<Inbox>,
}

impl Share {
    pub fn running(&mut self) -> bool {
        matches!(self.child.0.try_wait(), Ok(None))
    }
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn random_hex(bytes: usize) -> io::Result<String> {
    let mut random = vec![0; bytes];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

fn lan_address() -> io::Result<Ipv4Addr> {
    // Connecting a UDP socket selects the route without sending a packet.
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect("1.1.1.1:53")?;
    match socket.local_addr()?.ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() => Ok(ip),
        _ => Err(io::Error::other(
            "No private IPv4 LAN address found. Connect to Wi-Fi or Ethernet and try again.",
        )),
    }
}

fn open_selection(
    paths: &[PathBuf],
    home: &Path,
    private: &Path,
) -> io::Result<Vec<(std::ffi::OsString, File)>> {
    use rustix::fs::{Mode, OFlags, open};
    use std::{collections::HashSet, os::fd::AsRawFd};

    if paths.is_empty() || paths.len() > 512 {
        return Err(io::Error::other(
            "Select between 1 and 512 regular files to share.",
        ));
    }
    let mut names = HashSet::new();
    let mut files = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("Selection contains an invalid filename"))?;
        let file = File::from(open(
            path,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let resolved = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        if !file.metadata()?.is_file()
            || !resolved.starts_with(home)
            || resolved.starts_with(private)
        {
            return Err(io::Error::other(
                "Select regular files inside your home folder.",
            ));
        }
        if !names.insert(name.to_owned()) {
            return Err(io::Error::other(
                "Two selected files have the same name. Share them separately.",
            ));
        }
        files.push((name.to_owned(), file));
    }
    Ok(files)
}

fn stage_selection(private: &Path, files: &[(std::ffi::OsString, File)]) -> io::Result<TempDir> {
    use rustix::fs::{AtFlags, CWD, linkat};
    use std::os::fd::AsRawFd;

    let directory = private.join(format!("selection-{}", random_hex(16)?));
    fs::DirBuilder::new().mode(0o700).create(&directory)?;
    let stage = TempDir(directory);
    for (name, file) in files {
        // Use the opened inode so a filename replaced while the server starts cannot
        // silently change which file the share exposes.
        let pinned = format!("/proc/self/fd/{}", file.as_raw_fd());
        let destination = stage.0.join(name);
        match linkat(
            CWD,
            Path::new(&pinned),
            CWD,
            &destination,
            AtFlags::SYMLINK_FOLLOW,
        ) {
            Ok(()) => {}
            Err(
                rustix::io::Errno::XDEV | rustix::io::Errno::PERM | rustix::io::Errno::OPNOTSUPP,
            ) => {
                let mut source = File::open(pinned)?;
                let mut target = fs::OpenOptions::new()
                    .mode(0o600)
                    .write(true)
                    .create_new(true)
                    .open(destination)?;
                io::copy(&mut source, &mut target)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(stage)
}

struct Inbox(PathBuf);

impl Drop for Inbox {
    fn drop(&mut self) {
        // Received files stay in the chosen folder after the session stops.
        let _ = fs::remove_dir(&self.0);
    }
}

fn create_inbox(parent: &Path) -> io::Result<Inbox> {
    for index in 0..1000 {
        let name = if index == 0 {
            "Phone uploads".to_owned()
        } else {
            format!("Phone uploads ({index})")
        };
        let path = parent.join(name);
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(Inbox(path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "Could not choose an empty phone upload folder",
    ))
}

pub fn start(
    home: &Path,
    requested: &Path,
    protocol: Protocol,
    scope: Scope<'_>,
) -> io::Result<Share> {
    let home = fs::canonicalize(home)?;
    let root = fs::canonicalize(requested)?;
    let receiving = matches!(scope, Scope::Receive);
    let selection = match scope {
        Scope::Selection(paths) => Some(paths),
        _ => None,
    };
    if receiving && protocol != Protocol::Web {
        return Err(io::Error::other("Phone uploads require the web share."));
    }
    if selection.is_none() && (!root.starts_with(&home) || !root.is_dir()) {
        return Err(io::Error::other(
            "Only folders inside your home folder can be shared.",
        ));
    }
    let private = ensure_private_dir(&home)?;
    if selection.is_none() && root.starts_with(&private) {
        return Err(io::Error::other(
            "The private sharing settings folder cannot be shared.",
        ));
    }
    let selected = selection
        .map(|paths| open_selection(paths, &home, &private))
        .transpose()?;
    let selection_count = selected.as_ref().map(Vec::len);
    let selection_root = selected
        .as_deref()
        .map(|files| stage_selection(&private, files))
        .transpose()?;
    let password = match saved_password(&home)? {
        Some(password) => password,
        None => random_hex(16)?,
    };
    let (helper, port, scheme) = match protocol {
        Protocol::Web => ("filebrowser", SHARE_PORT, "https"),
        Protocol::Sftp => ("rclone", SFTP_PORT, "sftp"),
    };
    let server = home.join(".local/libexec/omarchy-files").join(helper);
    if !server.is_file() {
        return Err(io::Error::other(format!(
            "{helper} is missing. Run packaging/install-lan-helper.sh to install the sharing helpers."
        )));
    }
    let ip = lan_address()?;
    check_port(ip, port)?;
    let temp =
        TempDir(std::env::temp_dir().join(format!("omarchy-files-share-{}", random_hex(16)?)));
    fs::DirBuilder::new().mode(0o700).create(&temp.0)?;
    let qr = temp.0.join("qr.png");
    let url = format!("{scheme}://{ip}:{port}/");
    let status = Command::new("/usr/bin/qrencode")
        .args(["-s", "7", "-m", "3", "-o"])
        .arg(&qr)
        .arg(&url)
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Could not create the QR code."));
    }
    let inbox = receiving.then(|| create_inbox(&root)).transpose()?;
    let root = inbox.as_ref().map_or(root, |inbox| inbox.0.clone());
    let mut sandbox = Command::new("/usr/bin/bwrap");
    sandbox
        .env_clear()
        .env("HOME", "/state")
        .args([
            "--die-with-parent",
            "--new-session",
            "--unshare-all",
            "--share-net",
            "--ro-bind",
        ])
        .arg(&server)
        .arg("/server");
    let share_root = selection_root
        .as_ref()
        .map_or(root.as_path(), |stage| stage.0.as_path());
    sandbox
        .arg(if receiving { "--bind" } else { "--ro-bind" })
        .arg(share_root)
        .arg("/share");
    if selection_root.is_none()
        && let Ok(relative) = private.strip_prefix(&root)
    {
        sandbox
            .arg("--tmpfs")
            .arg(Path::new("/share").join(relative));
    }
    if protocol == Protocol::Sftp {
        let fingerprint = sftp_host_key(&private)?;
        let mut child = Server(
            sandbox
                .arg("--ro-bind")
                .arg(private.join("host-key"))
                .arg("/host-key")
                .args([
                    "--dev",
                    "/dev",
                    "--tmpfs",
                    "/state",
                    "--",
                    "/server",
                    "serve",
                    "sftp",
                    "/share",
                    "--config",
                    "/dev/null",
                    "--key",
                    "/host-key",
                    "--read-only",
                    "--user",
                    "files",
                    "--addr",
                    &format!("{ip}:{port}"),
                    "--dir-cache-time",
                    "10s",
                ])
                .args(if selection_count.is_none() {
                    &["--exclude", "**/.*"][..]
                } else {
                    &[]
                })
                .env("RCLONE_PASS", &password)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        wait_until_listening(&mut child, ip, port)?;
        return Ok(Share {
            protocol,
            root,
            selection_count,
            receiving,
            url,
            password,
            fingerprint,
            qr,
            child,
            _temp: temp,
            _selection: selection_root,
            _inbox: inbox,
        });
    }
    let key = temp.0.join("key.pem");
    let cert = temp.0.join("cert.pem");
    let status = Command::new("/usr/bin/openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-noenc",
            "-days",
            "1",
            "-subj",
            "/CN=Files LAN share",
            "-addext",
            &format!("subjectAltName=IP:{ip}"),
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-keyout",
        ])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Could not create the HTTPS certificate."));
    }
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let cert_info = Command::new("/usr/bin/openssl")
        .args(["x509", "-noout", "-fingerprint", "-sha256", "-in"])
        .arg(&cert)
        .output()?;
    if !cert_info.status.success() {
        return Err(io::Error::other("Could not inspect the HTTPS certificate."));
    }
    let fingerprint = String::from_utf8_lossy(&cert_info.stdout)
        .trim()
        .split_once('=')
        .map(|(_, value)| value.to_owned())
        .ok_or_else(|| io::Error::other("Invalid certificate fingerprint"))?;
    let config = temp.0.join("config.yaml");
    fs::write(
        &config,
        format!(
            r#"server:
  disableUpdateCheck: true
  numImageProcessors: 2
  cacheDir: /state/cache
  cacheDirMaxSizeMB: 256
  database:
    path: /state/filebrowser.sqlite
  sources:
    - path: /share
      name: Shared
      config:
        readOnly: {read_only}
        private: true
        createUserDir: false
        rules:
          - ignoreHidden: {ignore_hidden}
          - ignoreSymlinks: true
        defaultPermissions:
          configured: true
          view: true
          download: {read_only}
          modify: false
          create: {receiving}
          delete: false
auth:
  methods:
    password:
      enabled: true
      signup: false
http:
  listen: "{ip}"
  port: {port}
  tlsCert: /state/cert.pem
  tlsKey: /state/key.pem
  disableWebDAV: true
"#,
            read_only = !receiving,
            ignore_hidden = selection_count.is_none()
        ),
    )?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;
    let admin_password = random_hex(24)?;
    // Only the requested directory and the TLS material exist in the sandbox.
    // No write operations, anonymous access, or outside-root symlinks are enabled.
    let make_command = || {
        let mut command = Command::new(sandbox.get_program());
        command
            .args(sandbox.get_args())
            .env_clear()
            .env("HOME", "/state")
            .env("FILEBROWSER_ADMIN_PASSWORD", &admin_password)
            .arg("--bind")
            .arg(&temp.0)
            .arg("/state")
            .args([
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--chdir",
                "/state",
                "--",
                "/server",
                "-c",
                "/state/config.yaml",
            ]);
        command
    };
    let mut setup = make_command()
        .args(["user", "set", "files", "--password"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    write!(
        setup
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Could not initialize the share account."))?,
        "{password}\n"
    )?;
    let setup_output = setup.wait_with_output()?;
    if !setup_output.status.success() {
        let message = String::from_utf8_lossy(&setup_output.stderr)
            .replace(&password, "[redacted]")
            .replace(&admin_password, "[redacted]");
        return Err(io::Error::other(format!(
            "Could not initialize the share account: {message}"
        )));
    }
    let mut child = Server(
        make_command()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    wait_until_listening(&mut child, ip, port)?;
    Ok(Share {
        protocol,
        root,
        selection_count,
        receiving,
        url,
        password,
        fingerprint,
        qr,
        child,
        _temp: temp,
        _selection: selection_root,
        _inbox: inbox,
    })
}

fn check_port(ip: Ipv4Addr, port: u16) -> io::Result<()> {
    use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, socket_with, sockopt};

    let socket = socket_with(
        AddressFamily::INET,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    )?;
    // A previous TLS client can leave local connections in TIME_WAIT after Stop.
    sockopt::set_socket_reuseaddr(&socket, true)?;
    bind(&socket, &SocketAddrV4::new(ip, port)).map_err(|error| {
        if error == rustix::io::Errno::ADDRINUSE {
            io::Error::new(io::ErrorKind::AddrInUse, format!("Port {port} is already in use. Stop the other sharing session or application and try again."))
        } else {
            io::Error::new(io::Error::from(error).kind(), format!("Cannot listen on {ip}:{port}: {error}"))
        }
    })
}

fn wait_until_listening(child: &mut Server, ip: Ipv4Addr, port: u16) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if child.0.try_wait()?.is_some() {
            return Err(io::Error::other(
                "Could not start the sandboxed sharing server. Check bubblewrap and network access.",
            ));
        }
        if TcpStream::connect_timeout(
            &SocketAddrV4::new(ip, port).into(),
            Duration::from_millis(100),
        )
        .is_ok()
        {
            break;
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("The sharing server did not start."));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn sftp_host_key(private: &Path) -> io::Result<String> {
    let key = private.join("host-key");
    if !key.exists() {
        let staging = TempDir(private.join(format!(".key-{}", random_hex(12)?)));
        fs::DirBuilder::new().mode(0o700).create(&staging.0)?;
        let generated = staging.0.join("host-key");
        let status = Command::new("/usr/bin/ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&generated)
            .status()?;
        if !status.success() {
            return Err(io::Error::other("Could not generate the SFTP host key."));
        }
        match fs::hard_link(generated, &key) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let output = Command::new("/usr/bin/ssh-keygen")
        .args(["-lf"])
        .arg(key)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other("Could not read the SFTP host key."));
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .nth(1)
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("Could not read the SFTP host fingerprint."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    #[ignore = "requires LAN, curl, bubblewrap, OpenSSL, qrencode and File Browser Quantum"]
    fn selection_and_phone_inbox_have_separate_web_scopes() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let installed = home.join(".local/libexec/omarchy-files/filebrowser");
        let fixture = TempDir(home.join(format!(".scoped-files-test-{}", random_hex(8).unwrap())));
        fs::create_dir(&fixture.0).unwrap();
        let helpers = fixture.0.join(".local/libexec/omarchy-files");
        fs::create_dir_all(&helpers).unwrap();
        symlink(installed, helpers.join("filebrowser")).unwrap();

        let visible = fixture.0.join("chosen.txt");
        fs::write(&visible, b"visible").unwrap();
        fs::write(fixture.0.join("private.txt"), b"private").unwrap();
        let share = start(
            &fixture.0,
            &fixture.0,
            Protocol::Web,
            Scope::Selection(&[visible]),
        )
        .unwrap();
        let request = |share: &Share, path: &str, args: &[&str]| {
            let result = Command::new("curl")
                .args(["--silent", "--show-error", "--noproxy", "*", "--cacert"])
                .arg(share._temp.0.join("cert.pem"))
                .args(args)
                .arg(format!("{}{path}", share.url))
                .output()
                .unwrap();
            assert!(result.status.success());
            String::from_utf8(result.stdout).unwrap()
        };
        let sign_in = |share: &Share| {
            let cookie = share
                ._temp
                .0
                .join("test-cookies")
                .to_string_lossy()
                .into_owned();
            let status = request(
                share,
                "api/auth/login?username=files",
                &[
                    "-X",
                    "POST",
                    "-H",
                    &format!("X-Password: {}", share.password),
                    "-c",
                    &cookie,
                    "-o",
                    "/dev/null",
                    "-w",
                    "%{http_code}",
                ],
            );
            assert_eq!(status, "200");
            cookie
        };
        let cookie = sign_in(&share);
        let list = request(
            &share,
            "api/resources?source=Shared&path=%2F",
            &["-b", &cookie],
        );
        assert!(list.contains("chosen.txt"));
        assert!(!list.contains("private.txt"));
        let private = request(
            &share,
            "api/resources/download?source=Shared&file=%2Fprivate.txt",
            &["-b", &cookie, "-o", "/dev/null", "-w", "%{http_code}"],
        );
        assert!(!private.starts_with('2'));
        drop(share);
        let deadline = Instant::now() + Duration::from_secs(2);
        while check_port(lan_address().unwrap(), SHARE_PORT).is_err() {
            assert!(
                Instant::now() < deadline,
                "selected-file share did not stop"
            );
            thread::sleep(Duration::from_millis(20));
        }

        let inbox = start(&fixture.0, &fixture.0, Protocol::Web, Scope::Receive).unwrap();
        let cookie = sign_in(&inbox);
        let list = request(
            &inbox,
            "api/resources?source=Shared&path=%2F",
            &["-b", &cookie],
        );
        assert!(!list.contains("private.txt") && !list.contains("chosen.txt"));
        let status = request(
            &inbox,
            "api/resources?source=Shared&path=%2Ffrom-phone.txt",
            &[
                "-b",
                &cookie,
                "-X",
                "POST",
                "--data-binary",
                "from phone",
                "-w",
                "%{http_code}",
            ],
        );
        assert!(
            inbox.root.join("from-phone.txt").is_file(),
            "upload response: {status}"
        );
        let download = request(
            &inbox,
            "api/resources/download?source=Shared&file=%2Ffrom-phone.txt",
            &["-b", &cookie, "-o", "/dev/null", "-w", "%{http_code}"],
        );
        assert!(
            !download.starts_with('2'),
            "inbox download response: {download}"
        );
        let uploaded = inbox.root.join("from-phone.txt");
        drop(inbox);
        assert_eq!(fs::read(uploaded).unwrap(), b"from phone");
    }

    #[test]
    #[ignore = "requires LAN, curl with SFTP support, bubblewrap, ssh-keygen, qrencode and rclone"]
    fn sftp_persists_credentials_and_refuses_writes() {
        let fixture = TempDir(
            std::env::temp_dir().join(format!("files-sftp-test-{}", random_hex(8).unwrap())),
        );
        fs::create_dir(&fixture.0).unwrap();
        let helpers = fixture.0.join(".local/libexec/omarchy-files");
        fs::create_dir_all(&helpers).unwrap();
        let installed = PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".local/libexec/omarchy-files/rclone");
        symlink(installed, helpers.join("rclone")).unwrap();
        fs::write(fixture.0.join("video.mp4"), b"test media bytes").unwrap();
        symlink("/host-key", fixture.0.join("key-link")).unwrap();
        let password = "testing-SFTP-99";
        save_password(&fixture.0, Some(password)).unwrap();

        let share = start(&fixture.0, &fixture.0, Protocol::Sftp, Scope::Folder).unwrap();
        assert!(share.url.ends_with(":38466/"));
        assert_eq!(share.password, password);
        let request = |share: &Share, path: &str, password: &str, extra: &[&str]| {
            Command::new("curl")
                .args([
                    "--silent",
                    "--show-error",
                    "--insecure",
                    "--noproxy",
                    "*",
                    "--max-time",
                    "5",
                    "--user",
                ])
                .arg(format!("files:{password}"))
                .args(extra)
                .arg(format!("{}{path}", share.url))
                .output()
                .unwrap()
        };
        let download = request(&share, "video.mp4", password, &[]);
        assert!(
            download.status.success(),
            "{}",
            String::from_utf8_lossy(&download.stderr)
        );
        assert_eq!(download.stdout, b"test media bytes");
        let range = request(&share, "video.mp4", password, &["--range", "5-9"]);
        assert!(range.status.success());
        assert_eq!(range.stdout, b"media");
        assert!(
            !request(&share, "video.mp4", "incorrect-password", &[])
                .status
                .success()
        );
        assert!(!request(&share, "key-link", password, &[]).status.success());
        let input = fixture.0.join("video.mp4");
        assert!(
            !request(
                &share,
                "upload",
                password,
                &["--upload-file", input.to_str().unwrap()]
            )
            .status
            .success()
        );
        assert!(!fixture.0.join("upload").exists());

        let fingerprint = share.fingerprint.clone();
        drop(share);
        let deadline = Instant::now() + Duration::from_secs(2);
        while TcpStream::connect((lan_address().unwrap(), SFTP_PORT)).is_ok() {
            assert!(
                Instant::now() < deadline,
                "SFTP server remained reachable after stop"
            );
            thread::sleep(Duration::from_millis(20));
        }
        save_password(&fixture.0, Some("replacement-456")).unwrap();
        let restarted = start(&fixture.0, &fixture.0, Protocol::Sftp, Scope::Folder).unwrap();
        assert_eq!(restarted.fingerprint, fingerprint);
        assert!(
            !request(&restarted, "video.mp4", password, &[])
                .status
                .success()
        );
        assert!(
            request(&restarted, "video.mp4", "replacement-456", &[])
                .status
                .success()
        );
    }

    #[test]
    #[ignore = "requires LAN, curl, ffmpeg, bubblewrap, OpenSSL, qrencode and the File Browser helper"]
    fn sandboxed_web_login_protects_shared_folder() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let fixture = TempDir(home.join(format!(".files-lan-test-{}", random_hex(8).unwrap())));
        fs::create_dir(&fixture.0).unwrap();
        fs::write(fixture.0.join("hello.txt"), b"hello from test").unwrap();
        fs::write(fixture.0.join(".secret"), b"secret").unwrap();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 50, 30, 255]))
            .save(fixture.0.join("picture.png"))
            .unwrap();
        let video_status = Command::new("/usr/bin/ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=32x32:d=1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
                "-y",
            ])
            .arg(fixture.0.join("clip.mp4"))
            .status()
            .unwrap();
        assert!(video_status.success());
        symlink("/etc/passwd", fixture.0.join("outside")).unwrap();
        symlink("/state/key.pem", fixture.0.join("key-link")).unwrap();
        assert!(start(&home, Path::new("/etc"), Protocol::Web, Scope::Folder).is_err());
        let occupied =
            std::net::TcpListener::bind(SocketAddrV4::new(lan_address().unwrap(), SHARE_PORT))
                .unwrap();
        let error = start(&home, &fixture.0, Protocol::Web, Scope::Folder)
            .err()
            .expect("a port conflict must be reported");
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        drop(occupied);
        let share = start(&home, &fixture.0, Protocol::Web, Scope::Folder).unwrap();
        assert!(share.url.ends_with(":38465/"));
        let cookie = share._temp.0.join("cookies");
        let request = |path: &str, args: &[&str]| {
            let mut cmd = Command::new("curl");
            cmd.args(["--silent", "--show-error", "--noproxy", "*", "--cacert"])
                .arg(share._temp.0.join("cert.pem"));
            cmd.args(args).arg(format!("{}{path}", share.url));
            let result = cmd.output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            String::from_utf8_lossy(&result.stdout).into_owned()
        };
        let unauthorized = request(
            "api/resources?source=Shared&path=%2F",
            &["-o", "/dev/null", "-w", "%{http_code}"],
        );
        assert!(
            unauthorized == "401" || unauthorized == "403",
            "unauthenticated listing: {unauthorized}"
        );
        let bad = request(
            "api/auth/login?username=files",
            &[
                "-X",
                "POST",
                "-H",
                "X-Password: incorrect",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
            ],
        );
        assert_ne!(bad, "200");
        let cookie_path = cookie.to_str().unwrap();
        let login = request(
            "api/auth/login?username=files",
            &[
                "-X",
                "POST",
                "-H",
                &format!("X-Password: {}", share.password),
                "-c",
                cookie_path,
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
            ],
        );
        assert_eq!(login, "200", "login failed");
        let cookies = fs::read_to_string(&cookie).unwrap();
        assert!(
            cookies.contains("#HttpOnly_") && cookies.contains("TRUE"),
            "session cookie must be HttpOnly and Secure"
        );
        let user = request("api/users?username=files", &["-b", cookie_path]);
        let user: serde_json::Value = serde_json::from_str(&user).unwrap();
        assert_eq!(
            user["permissions"]["admin"], false,
            "share account is not an ordinary user"
        );
        let listing = request("api/resources?source=Shared&path=%2F", &["-b", cookie_path]);
        assert!(listing.contains("hello.txt"), "listing: {listing}");
        assert!(
            !listing.contains(".secret"),
            "hidden entry leaked: {listing}"
        );
        let link = request(
            "api/resources?source=Shared&path=%2Fkey-link&content=true",
            &["-b", cookie_path],
        );
        assert!(
            !link.contains("PRIVATE KEY"),
            "symlink exposed TLS key: {link}"
        );
        let link = request(
            "api/resources/download?source=Shared&file=%2Fkey-link",
            &["-b", cookie_path],
        );
        assert!(
            !link.contains("PRIVATE KEY"),
            "symlink download exposed TLS key: {link}"
        );
        // Hidden entries are not a security boundary in the upstream server.
        // The UI warns that anyone with the password can access them.
        let hidden = request(
            "api/resources?source=Shared&path=%2F.secret&content=true",
            &["-b", cookie_path, "-o", "/dev/null", "-w", "%{http_code}"],
        );
        assert_eq!(hidden, "200");
        let parsed: serde_json::Value = serde_json::from_str(&listing).unwrap();
        let token = parsed["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == "clip.mp4")
            .unwrap()["viewToken"]
            .as_str()
            .unwrap();
        let image_status = request(
            "api/resources/download?source=Shared&file=%2Fpicture.png",
            &["-b", cookie_path, "-o", "/dev/null", "-w", "%{http_code}"],
        );
        assert_eq!(image_status, "200");
        let preview = request(
            "api/resources/preview?source=Shared&path=%2Fpicture.png&inline=true",
            &["-b", cookie_path, "-o", "/dev/null", "-w", "%{http_code}"],
        );
        assert_eq!(preview, "200", "image preview failed");
        let stream = request(
            &format!("api/media/stream?source=Shared&file=%2Fclip.mp4&viewToken={token}"),
            &[
                "-b",
                cookie_path,
                "-H",
                "Range: bytes=0-99",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
            ],
        );
        assert_eq!(stream, "206", "video range request failed");
        let write = request(
            "api/resources?source=Shared&path=%2Fnew-file",
            &[
                "-b",
                cookie_path,
                "-X",
                "POST",
                "--data-binary",
                "test",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
            ],
        );
        assert!(
            !write.starts_with('2'),
            "write unexpectedly succeeded: {write}"
        );
        assert!(!fixture.0.join("new-file").exists());
        let address = share
            .url
            .trim_start_matches("https://")
            .trim_end_matches('/')
            .to_owned();
        drop(share);
        let deadline = Instant::now() + Duration::from_secs(2);
        while TcpStream::connect(&address).is_ok() {
            assert!(
                Instant::now() < deadline,
                "server remained reachable after stop"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}
