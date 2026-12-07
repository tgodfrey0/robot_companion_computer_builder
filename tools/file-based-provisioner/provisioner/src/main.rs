use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CONFIG: &str = "/etc/robot-provision/config.env";
const STATE_DIR: &str = "/var/lib/robot-provision";
const STEP_DIR: &str = "/var/lib/robot-provision/steps";
const BOOTSTRAP_PENDING: &str = "/var/lib/robot-provision/bootstrap-pending-steps";
const PACKAGES_PENDING: &str = "/var/lib/robot-provision/packages-pending-steps";

const DEV_PACKAGES: &[&str] = &[
    "build-essential",
    "gcc",
    "g++",
    "clang",
    "cmake",
    "cargo",
    "rustc",
];
const PYTHON_PACKAGES: &[&str] = &["python3-pip", "python3-dev"];
const RESEARCH_PACKAGES: &[&str] = &[
    "wget",
    "htop",
    "tmux",
    "net-tools",
    "iproute2",
    "usbutils",
    "i2c-tools",
    "vim-tiny",
    "rsync",
    "iw",
    "can-utils",
];

fn run(program: &str, args: &[&str]) -> io::Result<()> {
    println!(
        "[robot-provisioner] {program} {}",
        args.iter().take(2).copied().collect::<Vec<_>>().join(" ")
    );
    let status = Command::new(program).args(args).status()?;
    if !status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("{program} failed with {status}"),
        ));
    }
    Ok(())
}

fn apt(args: &[&str]) -> io::Result<()> {
    println!("[robot-provisioner] apt-get {}", args.join(" "));
    let status = Command::new("apt-get")
        .args([
            "-o",
            "Acquire::Retries=5",
            "-o",
            "Acquire::http::Timeout=30",
            "-o",
            "Acquire::https::Timeout=30",
            "-o",
            "APT::Keep-Downloaded-Packages=false",
        ])
        .args(args)
        .status()?;
    if !status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!(
                "apt-get {} failed with {status}",
                args.first().copied().unwrap_or("")
            ),
        ));
    }
    Ok(())
}

fn log_disk_usage(label: &str) {
    println!("[robot-provisioner] Disk usage ({label})");
    let _ = Command::new("df").args(["-h", "/"]).status();
    let _ = Command::new("lsblk")
        .args(["-o", "NAME,SIZE,FSTYPE,MOUNTPOINT"])
        .status();
}

fn clean_apt_state() {
    println!("[robot-provisioner] Cleaning apt cache and partial index files");
    let _ = apt(&["clean"]);
    if let Ok(entries) = fs::read_dir("/var/lib/apt/lists/partial") {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

struct RootDevice {
    disk: String,
    partition: String,
    device: String,
}

fn root_device() -> Option<RootDevice> {
    let source = output("findmnt", &["-no", "SOURCE", "/"]).ok()?;
    let source = if source == "/dev/root" {
        fs::canonicalize("/dev/root")
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or(source)
    } else {
        source
    };
    if !source.starts_with("/dev/") {
        return None;
    }
    let mut end = source.len();
    while end > 0 && source.as_bytes()[end - 1].is_ascii_digit() {
        end -= 1;
    }
    if end == source.len() {
        return None;
    }
    let partition = source[end..].to_string();
    let mut disk = source[..end].to_string();
    if disk.ends_with('p') {
        disk.pop();
    }
    Some(RootDevice {
        disk,
        partition,
        device: source,
    })
}

fn expand_rootfs() -> io::Result<()> {
    log_disk_usage("before root filesystem expansion");
    if let Some(root) = root_device() {
        println!(
            "[robot-provisioner] Growing {} partition {}",
            root.disk, root.partition
        );
        match Command::new("growpart")
            .args([&root.disk, &root.partition])
            .status()
        {
            Ok(status) if status.success() => println!("[robot-provisioner] growpart complete"),
            Ok(status) => println!("[robot-provisioner] growpart returned {status}; continuing"),
            Err(error) => println!("[robot-provisioner] growpart unavailable: {error}; continuing"),
        }
        let fstype = output("stat", &["-f", "-c", "%T", "/"]).unwrap_or_default();
        if fstype.starts_with("ext") {
            match Command::new("resize2fs").arg(&root.device).status() {
                Ok(status) if status.success() => {
                    println!("[robot-provisioner] resize2fs complete")
                }
                Ok(status) => println!("[robot-provisioner] resize2fs returned {status}"),
                Err(error) => println!("[robot-provisioner] resize2fs unavailable: {error}"),
            }
        }
    } else {
        println!("[robot-provisioner] Could not identify root partition; skipping growpart");
    }
    log_disk_usage("after root filesystem expansion");
    Ok(())
}

fn package_installed(name: &str) -> bool {
    match Command::new("dpkg-query")
        .args(["-W", "-f=${Status}", name])
        .output()
    {
        Ok(output) => {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("install ok installed")
        }
        Err(_) => false,
    }
}

fn apt_install<S: AsRef<str>>(packages: &[S]) -> io::Result<()> {
    let mut install: Vec<&str> = vec!["install", "-y", "--no-install-recommends"];
    install.extend(packages.iter().map(|package| package.as_ref()));
    let result = apt(&install);
    // Free downloaded archives even after a failed install so the next retry
    // starts with as much space as possible.
    let _ = apt(&["clean"]);
    result
}

struct StepTracker {
    pending_path: &'static str,
    pending: Vec<String>,
}

impl StepTracker {
    fn new(pending_path: &'static str) -> Self {
        let pending = fs::read_to_string(pending_path)
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        Self {
            pending_path,
            pending,
        }
    }

    fn is_done(&self, name: &str) -> bool {
        Path::new(STEP_DIR).join(name).exists()
    }

    fn mark_pending(&mut self, name: &str, reason: &str) {
        println!("[robot-provisioner] STEP {name}: pending ({reason})");
        if !self.pending.iter().any(|pending| pending == name) {
            self.pending.push(name.to_string());
        }
    }

    fn run<F>(&mut self, name: &str, deps: &[&str], op: F) -> bool
    where
        F: FnOnce() -> io::Result<()>,
    {
        if self.is_done(name) {
            println!("[robot-provisioner] STEP {name}: already complete");
            return true;
        }
        for dep in deps {
            if !self.is_done(dep) {
                self.mark_pending(name, &format!("waiting for {dep}"));
                return false;
            }
        }
        println!("[robot-provisioner] STEP {name}: start");
        match op() {
            Ok(()) => match write(Path::new(STEP_DIR).join(name), "done\n", 0o600) {
                Ok(()) => {
                    self.pending.retain(|pending| pending != name);
                    println!("[robot-provisioner] STEP {name}: OK");
                    true
                }
                Err(error) => {
                    eprintln!(
                        "[robot-provisioner] STEP {name}: could not record completion: {error}"
                    );
                    self.mark_pending(name, "could not record completion");
                    false
                }
            },
            Err(error) => {
                eprintln!("[robot-provisioner] STEP {name}: FAILED: {error}");
                self.mark_pending(name, "failed");
                false
            }
        }
    }

    fn finish(&self) -> io::Result<()> {
        if self.pending.is_empty() {
            let _ = fs::remove_file(self.pending_path);
            Ok(())
        } else {
            write(self.pending_path, &(self.pending.join("\n") + "\n"), 0o600)?;
            Err(io::Error::new(
                io::ErrorKind::Other,
                format!(
                    "provisioning steps still pending: {}",
                    self.pending.join(", ")
                ),
            ))
        }
    }
}

fn wait_for_ubuntu_network() -> io::Result<()> {
    for attempt in 1..=12 {
        let resolved = Command::new("getent")
            .args(["hosts", "ports.ubuntu.com"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if resolved {
            println!("[robot-provisioner] Ubuntu package host resolves");
            return Ok(());
        }
        println!("[robot-provisioner] Waiting for WiFi/DNS ({attempt}/12)");
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "cannot resolve ports.ubuntu.com; check WiFi credentials and DNS",
    ))
}

fn install_pixi() -> io::Result<()> {
    let installer = "/run/pixi-install.sh";
    println!("[robot-provisioner] Downloading Pixi installer");
    run(
        "curl",
        &[
            "-fL",
            "--retry",
            "8",
            "--retry-all-errors",
            "--retry-delay",
            "15",
            "https://pixi.sh/install.sh",
            "-o",
            installer,
        ],
    )?;
    let status = Command::new("env")
        .args([
            "HOME=/root",
            "PIXI_BIN_DIR=/usr/local/bin",
            "PIXI_NO_PATH_UPDATE=1",
            "PIXI_NO_TELEMETRY=1",
            "DO_NOT_TRACK=1",
            "bash",
            installer,
        ])
        .status()?;
    let _ = fs::remove_file(installer);
    if !status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("Pixi installer failed with {status}"),
        ));
    }
    run("pixi", &["--version"])
}

fn output(program: &str, args: &[&str]) -> io::Result<String> {
    let out = Command::new(program).args(args).output()?;
    if !out.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("{program} failed"),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn read_config() -> io::Result<HashMap<String, String>> {
    let text = fs::read_to_string(CONFIG)?;
    Ok(text
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect())
}

fn get<'a>(cfg: &'a HashMap<String, String>, key: &str, fallback: &'a str) -> &'a str {
    cfg.get(key)
        .map(String::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback)
}
fn enabled(cfg: &HashMap<String, String>, key: &str) -> bool {
    get(cfg, key, "0") == "1"
}

fn b64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for ch in input.bytes().filter(|b| *b != b'=') {
        let value = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 255) as u8);
        }
    }
    Some(out)
}

fn decode_config(cfg: &HashMap<String, String>, key: &str) -> String {
    b64_decode(get(cfg, key, ""))
        .and_then(|v| String::from_utf8(v).ok())
        .unwrap_or_default()
}

fn yaml_quote(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    )
}

fn persist_wifi_config(cfg: &HashMap<String, String>) -> io::Result<()> {
    let count = get(cfg, "WIFI_COUNT", "0")
        .parse::<usize>()
        .unwrap_or(0)
        .min(8);
    if count == 0 {
        return Ok(());
    }
    let mut netplan = String::from(
        "network:\n  version: 2\n  wifis:\n    wlan0:\n      dhcp4: true\n      optional: true\n      access-points:\n",
    );
    for index in 0..count {
        let ssid = decode_config(cfg, &format!("WIFI_{index}_SSID_B64"));
        let password = decode_config(cfg, &format!("WIFI_{index}_PASSWORD_B64"));
        if ssid.is_empty() || password.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("WiFi network {index} is missing its SSID or password"),
            ));
        }
        netplan.push_str(&format!(
            "        {}:\n          password: {}\n",
            yaml_quote(&ssid),
            yaml_quote(&password)
        ));
    }
    // Keep robot WiFi outside cloud-init's generated 50-cloud-init.yaml. The
    // NoCloud seed is deliberately removed after provisioning, and cloud-init
    // may regenerate its file on a later boot; this separate file persists.
    write("/etc/netplan/99-robot-wifi.yaml", &netplan, 0o600)?;
    Ok(())
}

fn write(path: impl AsRef<Path>, body: &str, mode: u32) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, body)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

fn hostname(cfg: &HashMap<String, String>) -> io::Result<String> {
    let prefix = get(cfg, "HOSTNAME_PREFIX", "robot").to_lowercase();
    if prefix.is_empty()
        || !prefix
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid hostname prefix",
        ));
    }
    let wlan = Path::new("/sys/class/net/wlan0/address");
    let mac = if wlan.exists() {
        fs::read_to_string(wlan)?
    } else {
        let entries = fs::read_dir("/sys/class/net")?;
        let mut found = None;
        for entry in entries.flatten() {
            if entry.file_name() == "lo" {
                continue;
            }
            let p = entry.path().join("address");
            if p.exists() {
                found = Some(fs::read_to_string(p)?);
                break;
            }
        }
        found.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no network MAC address found")
        })?
    };
    let normalized = mac.trim().replace(':', "-");
    let suffix = normalized
        .get(normalized.len().saturating_sub(8)..)
        .unwrap_or(&normalized);
    Ok(format!("{prefix}-{suffix}").to_lowercase())
}

fn setup_uart() -> io::Result<()> {
    let config = Path::new("/boot/firmware/config.txt");
    if config.exists() {
        let old = fs::read_to_string(config)?;
        let mut lines: Vec<&str> = old
            .lines()
            .filter(|l| !l.starts_with("enable_uart="))
            .collect();
        lines.push("enable_uart=1");
        fs::write(config, lines.join("\n") + "\n")?;
    }
    let cmdline = Path::new("/boot/firmware/cmdline.txt");
    if cmdline.exists() {
        let old = fs::read_to_string(cmdline)?;
        let filtered = old
            .split_whitespace()
            .filter(|s| !s.starts_with("console=serial0"))
            .collect::<Vec<_>>()
            .join(" ");
        fs::write(cmdline, filtered + "\n")?;
    }
    write(
        "/etc/udev/rules.d/99-ttyAMA.rules",
        "KERNEL==\"ttyAMA0\", OWNER=\"root\", GROUP=\"dialout\", MODE=\"0660\"\n",
        0o644,
    )
}

fn setup_camera() -> io::Result<()> {
    let config = Path::new("/boot/firmware/config.txt");
    if !config.exists() {
        return Ok(());
    }
    let mut text = fs::read_to_string(config)?;
    for option in ["start_x=1", "gpu_mem=128"] {
        if !text.lines().any(|l| l.trim() == option) {
            text.push_str(option);
            text.push('\n');
        }
    }
    fs::write(config, text)
}

fn install_ros(cfg: &HashMap<String, String>, user: &str) -> io::Result<()> {
    let distro = get(cfg, "ROS_DISTRO", "jazzy");
    if distro != "jazzy" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only ROS 2 Jazzy is configured for Ubuntu 24.04",
        ));
    }
    apt(&[
        "install",
        "-y",
        "curl",
        "ca-certificates",
        "git",
        "python3-rosdep",
        "python3-vcstool",
        "locales",
    ])?;
    let version = "1.3.0";
    let deb = format!("/run/ros2-apt-source_{version}.noble_all.deb");
    let url=format!("https://github.com/ros-infrastructure/ros-apt-source/releases/download/{version}/ros2-apt-source_{version}.noble_all.deb");
    run("curl", &["-fL", "-o", &deb, &url])?;
    run("dpkg", &["-i", &deb])?;
    let _ = fs::remove_file(&deb);
    apt(&["update"])?;
    apt(&[
        "install",
        "-y",
        "--no-install-recommends",
        "ros-jazzy-ros-base",
        "ros-dev-tools",
        "python3-colcon-common-extensions",
        "python3-argcomplete",
        "libboost-system-dev",
        "libudev-dev",
        "ros-jazzy-hls-lfcd-lds-driver",
        "ros-jazzy-turtlebot3-msgs",
        "ros-jazzy-dynamixel-sdk",
        "ros-jazzy-xacro",
        "ros-jazzy-image-transport-plugins",
    ])?;
    if !Path::new("/etc/ros/rosdep/sources.list.d/20-default.list").exists() {
        run("rosdep", &["init"])?;
    }
    let workspace = PathBuf::from(format!("/home/{user}/colcon_ws"));
    let src = workspace.join("src");
    fs::create_dir_all(&src)?;
    clone_branch(
        "https://github.com/ROBOTIS-GIT/turtlebot3.git",
        "jazzy",
        &src.join("turtlebot3"),
    )?;
    clone_branch(
        "https://github.com/ROBOTIS-GIT/ld08_driver.git",
        "jazzy",
        &src.join("ld08_driver"),
    )?;
    clone_default(
        "https://github.com/ROBOTIS-GIT/coin_d4_driver.git",
        &src.join("coin_d4_driver"),
    )?;
    for name in [
        "turtlebot3/turtlebot3_cartographer",
        "turtlebot3/turtlebot3_navigation2",
    ] {
        let _ = fs::remove_dir_all(src.join(name));
    }
    let _ = Command::new("chown")
        .args(["-R", &format!("{user}:{user}"), workspace.to_str().unwrap()])
        .status();
    run("runuser", &["-u", user, "--", "rosdep", "update"])?;
    run(
        "rosdep",
        &[
            "install",
            "--from-paths",
            src.to_str().unwrap(),
            "--ignore-src",
            "-r",
            "-y",
        ],
    )?;
    let model = if get(cfg, "ROBOT_MODEL", "burger") == "waffle" {
        "waffle_pi"
    } else {
        "burger"
    };
    let env=format!("source /opt/ros/jazzy/setup.bash\n[ ! -f /home/{user}/colcon_ws/install/setup.bash ] || source /home/{user}/colcon_ws/install/setup.bash\nexport ROS_DOMAIN_ID={}\nexport LDS_MODEL={}\nexport TURTLEBOT3_MODEL={model}\nexport OPENCR_MODEL={model}\nalias bringup=\"ros2 launch turtlebot3_bringup robot.launch.py\"\n",get(cfg,"ROS_DOMAIN_ID","30"),get(cfg,"LDS_MODEL","LDS-02"));
    write("/etc/profile.d/90-robot-ros.sh", &env, 0o644)?;
    let build=format!("cd /home/{user}/colcon_ws && source /opt/ros/jazzy/setup.bash && colcon build --symlink-install --parallel-workers 1");
    run("runuser", &["-u", user, "--", "bash", "-lc", &build])?;
    let _ = Command::new("chown")
        .args([
            "-R",
            &format!("{user}:{user}",),
            workspace.to_str().unwrap(),
        ])
        .status();
    Ok(())
}

fn clone_branch(url: &str, branch: &str, path: &Path) -> io::Result<()> {
    if path.join(".git").exists() {
        return Ok(());
    }
    if path.exists() {
        fs::remove_dir_all(path)?;
    }
    let status = Command::new("git")
        .args([
            "clone",
            "--depth",
            "1",
            "--branch",
            branch,
            url,
            path.to_str().unwrap(),
        ])
        .status()?;
    if !status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("git clone failed: {url} branch {branch}"),
        ));
    }
    Ok(())
}
fn clone_default(url: &str, path: &Path) -> io::Result<()> {
    if path.join(".git").exists() {
        return Ok(());
    }
    if path.exists() {
        fs::remove_dir_all(path)?;
    }
    let status = Command::new("git")
        .args(["clone", "--depth", "1", url, path.to_str().unwrap()])
        .status()?;
    if !status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("git clone failed: {url}"),
        ));
    }
    Ok(())
}

fn install_mavlink(cfg: &HashMap<String, String>) -> io::Result<()> {
    apt(&[
        "install",
        "-y",
        "git",
        "meson",
        "ninja-build",
        "pkg-config",
        "libsystemd-dev",
        "libglib2.0-dev",
        "libconfig++-dev",
        "libeigen3-dev",
    ])?;
    let source = Path::new("/usr/local/src/mavlink-router");
    fs::create_dir_all(source.parent().unwrap())?;
    if !source.exists() {
        run(
            "git",
            &[
                "clone",
                "https://github.com/mavlink-router/mavlink-router.git",
                source.to_str().unwrap(),
            ],
        )?;
        run(
            "git",
            &[
                "-C",
                source.to_str().unwrap(),
                "checkout",
                "42529d55b665e0a9a29e424e186f514c56c2e5b5",
            ],
        )?;
    }
    // MAVLink Router's meson.build references dialects from its MAVLink C
    // library submodule (including ardupilotmega), so a plain clone cannot
    // configure the build.
    run(
        "git",
        &[
            "-C",
            source.to_str().unwrap(),
            "submodule",
            "update",
            "--init",
            "--recursive",
        ],
    )?;
    let meson_build = Path::new("/usr/local/src/mavlink-router/build/meson-private").exists();
    if meson_build {
        run(
            "meson",
            &[
                "setup",
                "--reconfigure",
                "/usr/local/src/mavlink-router/build",
                "/usr/local/src/mavlink-router",
                "--prefix=/usr",
            ],
        )?;
    } else {
        run(
            "meson",
            &[
                "setup",
                "/usr/local/src/mavlink-router/build",
                "/usr/local/src/mavlink-router",
                "--prefix=/usr",
            ],
        )?;
    }
    run("ninja", &["-C", "/usr/local/src/mavlink-router/build"])?;
    run(
        "ninja",
        &["-C", "/usr/local/src/mavlink-router/build", "install"],
    )?;
    let device = get(cfg, "MAVLINK_UART_DEVICE", "/dev/serial0");
    if !device.starts_with("/dev/")
        || !device
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_-".contains(c))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid MAVLink UART device path",
        ));
    }
    let baud = get(cfg, "MAVLINK_UART_BAUD", "921600");
    if !baud.chars().all(|c| c.is_ascii_digit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid MAVLink UART baud",
        ));
    }
    let port = get(cfg, "MAVLINK_UDP_PORT", "14550");
    if !port.chars().all(|c| c.is_ascii_digit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid MAVLink UDP port",
        ));
    }
    let config=format!("[General]\nMavlinkDialect=ardupilotmega\nTcpServerPort=0\n\n[UartEndpoint flight_controller]\nDevice={device}\nBaud={baud}\n\n[UdpEndpoint ground_station]\nMode=Server\nAddress=0.0.0.0\nPort={port}\n");
    write("/etc/mavlink-router/main.conf", &config, 0o644)?;
    run("systemctl", &["daemon-reload"])?;
    run("systemctl", &["disable", "--now", "mavlink-router.service"])
}

fn setup_opencr(user: &str) -> io::Result<()> {
    run("dpkg", &["--add-architecture", "armhf"])?;
    apt(&["update"])?;
    apt(&[
        "install",
        "-y",
        "libc6:armhf",
        "gcc-arm-linux-gnueabihf",
        "curl",
    ])?;
    let archive = "/run/opencr_update.tar.bz2";
    run("curl",&["-fL","-o",archive,"https://github.com/ROBOTIS-GIT/OpenCR-Binaries/raw/master/turtlebot3/ROS2/latest/opencr_update.tar.bz2"])?;
    fs::create_dir_all("/opt/opencr")?;
    run("tar", &["xjf", archive, "-C", "/opt/opencr"])?;
    let _ = fs::remove_file(archive);
    let unit="[Unit]\nDescription=Flash TurtleBot3 OpenCR firmware\nConditionPathExists=!/var/lib/robot-provision/opencr-complete\n\n[Service]\nType=oneshot\nExecStart=/usr/local/sbin/robot-provisioner --flash-opencr\nExecStartPost=/usr/bin/touch /var/lib/robot-provision/opencr-complete\nRestart=on-failure\nRestartSec=30s\nTimeoutStartSec=180s\n\n[Install]\nWantedBy=multi-user.target\n";
    write("/etc/systemd/system/robot-opencr.service", unit, 0o644)?;
    write("/etc/udev/rules.d/99-turtlebot3-cdc.rules","# TurtleBot3 OpenCR\nSUBSYSTEM==\"tty\", ATTRS{idVendor}==\"2341\", ATTRS{idProduct}==\"0042\", MODE=\"0660\", GROUP=\"dialout\"\nSUBSYSTEM==\"tty\", ATTRS{idVendor}==\"2341\", ATTRS{idProduct}==\"0042\", SYMLINK+=\"ttyACM0\"\n",0o644)?;
    let _ = Command::new("chown")
        .args(["-R", &format!("{user}:{user}"), "/opt/opencr"])
        .status();
    run("udevadm", &["control", "--reload-rules"])?;
    run("systemctl", &["daemon-reload"])?;
    run("systemctl", &["enable", "--now", "robot-opencr.service"])
}

fn flash_opencr() -> io::Result<()> {
    for _ in 0..120 {
        if Path::new("/dev/ttyACM0").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    if !Path::new("/dev/ttyACM0").exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "OpenCR device /dev/ttyACM0 not present",
        ));
    }
    let cfg = read_config()?;
    let model = if get(&cfg, "ROBOT_MODEL", "burger") == "waffle" {
        "waffle_pi"
    } else {
        "burger"
    };
    let firmware = format!("{model}.opencr");
    run(
        "/opt/opencr/opencr_update/update.sh",
        &["/dev/ttyACM0", firmware.as_str()],
    )
}

fn setup_bringup(cfg: &HashMap<String, String>, user: &str) -> io::Result<()> {
    let service=format!("[Unit]\nDescription=TurtleBot3 ROS bringup\nAfter=network-online.target robot-opencr.service\nWants=network-online.target\n\n[Service]\nType=simple\nUser={user}\nSupplementaryGroups=dialout video render\nWorkingDirectory=/home/{user}/colcon_ws\nExecStart=/usr/bin/bash -lc 'source /etc/profile.d/90-robot-ros.sh && {}'\nRestart=on-failure\nRestartSec=10s\n\n[Install]\nWantedBy=multi-user.target\n",get(cfg,"BRINGUP_COMMAND","ros2 launch turtlebot3_bringup robot.launch.py"));
    write("/etc/systemd/system/robot-bringup.service", &service, 0o644)?;
    run("systemctl", &["daemon-reload"])?;
    run("systemctl", &["enable", "--now", "robot-bringup.service"])
}

fn configure_user(cfg: &mut HashMap<String, String>) -> io::Result<String> {
    let user = get(cfg, "ROBOT_USER", "robot").to_string();
    if !user
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        || user.is_empty()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid robot account name",
        ));
    }
    let exists = Command::new("id")
        .args(["-u", user.as_str()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success();
    let mut available = Vec::new();
    for group in ["sudo", "dialout", "video", "render", "i2c", "spi"] {
        if Command::new("getent")
            .args(["group", group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            available.push(group);
        }
    }
    let groups = available.join(",");
    if exists {
        run("usermod", &["-aG", &groups, user.as_str()])?;
    } else {
        run(
            "useradd",
            &[
                "--create-home",
                "--shell",
                "/bin/bash",
                "--groups",
                &groups,
                user.as_str(),
            ],
        )?;
    }
    write(
        format!("/etc/sudoers.d/robot-{user}"),
        &format!("{user} ALL=(ALL) NOPASSWD:ALL\n"),
        0o440,
    )?;
    let password = decode_config(cfg, "ROBOT_PASSWORD_B64");
    let password_marker = Path::new("/var/lib/robot-provision/password-set");
    if !password.is_empty() {
        if password.contains([':', '\n', '\r']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "robot password contains a forbidden delimiter",
            ));
        }
        let mut child = Command::new("chpasswd").stdin(Stdio::piped()).spawn()?;
        write!(child.stdin.take().unwrap(), "{user}:{password}\n")?;
        if !child.wait()?.success() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "chpasswd failed to set robot password",
            ));
        }
        write(password_marker, "password configured\n", 0o600)?;
        cfg.insert("ROBOT_PASSWORD_B64".into(), String::new());
        let rewritten = cfg
            .iter()
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect::<String>();
        write(CONFIG, &rewritten, 0o600)?;
    } else if !password_marker.exists() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "robot login password is missing",
        ));
    }
    let keys = decode_config(cfg, "SSH_AUTHORIZED_KEYS_B64");
    if !keys.trim().is_empty() {
        let dir = format!("/home/{user}/.ssh");
        fs::create_dir_all(&dir)?;
        write(format!("{dir}/authorized_keys"), &(keys + "\n"), 0o600)?;
        let _ = Command::new("chown")
            .args(["-R", &format!("{user}:{user}"), &dir])
            .status();
    }
    // Cloud-init may have created the account without a usable home directory,
    // or a previous provisioning attempt may have removed it. Make sure the
    // robot account always has a home directory with the default skeleton.
    let home = format!("/home/{}", user);
    if !Path::new(&home).exists() {
        fs::create_dir_all(&home)?;
        let _ = Command::new("cp")
            .args(["-a", "/etc/skel/.", &home])
            .status();
    }
    let _ = Command::new("chown")
        .args(["-R", &format!("{}:{}", user, user), &home])
        .status();
    Ok(user)
}

fn setup_ssh() -> io::Result<()> {
    write(
        "/etc/ssh/sshd_config.d/00-robot-password-auth.conf",
        "PasswordAuthentication yes\n",
        0o644,
    )?;
    // Ubuntu's OpenSSH server expects its privilege-separation directory to
    // exist at runtime. On some cloud images the package does not create it,
    // causing ssh.service to fail on first start (and again after each boot).
    // Let systemd manage the directory on every service start, and create it
    // now so the validation/start below also succeeds in the current boot.
    write(
        "/etc/systemd/system/ssh.service.d/robot-runtime-directory.conf",
        "[Service]\nRuntimeDirectory=sshd\nRuntimeDirectoryMode=0755\n",
        0o644,
    )?;
    fs::create_dir_all("/run/sshd")?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions("/run/sshd", fs::Permissions::from_mode(0o755))?;
    run("systemctl", &["daemon-reload"])?;
    run("sshd", &["-t"])?;
    run("systemctl", &["enable", "--now", "ssh.service"])?;
    run("systemctl", &["reload", "ssh.service"])
}

fn tailscale_connected() -> bool {
    Command::new("tailscale")
        .args(["status", "--peers=false"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn tailscale(cfg: &mut HashMap<String, String>, name: &str) -> io::Result<()> {
    let key = decode_config(cfg, "TAILSCALE_AUTHKEY_B64");
    if key.is_empty() {
        return Ok(());
    }
    if !Command::new("sh")
        .args(["-c", "command -v tailscale"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success()
    {
        let script = "/run/tailscale-install.sh";
        // apt may restart networking while installing or upgrading
        // wpa_supplicant. Wait for it to come back before fetching Tailscale,
        // then let curl ride out brief DNS/link interruptions itself.
        wait_for_ubuntu_network()?;
        run(
            "curl",
            &[
                "-fsSL",
                "--connect-timeout",
                "15",
                "--max-time",
                "90",
                "--retry",
                "8",
                "--retry-all-errors",
                "--retry-delay",
                "10",
                "https://tailscale.com/install.sh",
                "-o",
                script,
            ],
        )?;
        run("sh", &[script])?;
        let _ = fs::remove_file(script);
    }
    run("systemctl", &["enable", "--now", "tailscaled.service"])?;
    wait_for_ubuntu_network()?;
    if tailscale_connected() {
        println!("[robot-provisioner] Tailscale already connected; skipping tailscale up");
    } else {
        write(
            "/etc/robot-provision/tailscale-authkey",
            &(key + "\n"),
            0o600,
        )?;
        let key_arg = "--auth-key=file:/etc/robot-provision/tailscale-authkey";
        if enabled(cfg, "TAILSCALE_SSH") {
            run("tailscale", &["up", key_arg, "--hostname", name, "--ssh"])?;
        } else {
            run("tailscale", &["up", key_arg, "--hostname", name])?;
        }
    }
    let _ = fs::remove_file("/etc/robot-provision/tailscale-authkey");
    cfg.insert("TAILSCALE_AUTHKEY_B64".into(), String::new());
    let rewritten = cfg
        .iter()
        .map(|(k, v)| format!("{k}={v}\n"))
        .collect::<String>();
    write(CONFIG, &rewritten, 0o600)
}

fn cleanup_seed() {
    for root in ["/boot/firmware", "/boot"] {
        for file in ["user-data", "meta-data", "network-config"] {
            let _ = fs::remove_file(Path::new(root).join(file));
        }
    }
    for file in [
        "user-data.txt",
        "network-config",
        "instance-data-sensitive.json",
    ] {
        let _ = fs::remove_file(Path::new("/var/lib/cloud/instance").join(file));
    }
    // The NoCloud seed is removed above. Stop cloud-init from regenerating a
    // conflicting 50-cloud-init.yaml on a later boot; robot WiFi persists in
    // /etc/netplan/99-robot-wifi.yaml.
    let _ = write(
        "/etc/cloud/cloud.cfg.d/99-disable-network-config.cfg",
        "network:\n  config: disabled\n",
        0o644,
    );
}

fn provision() -> io::Result<()> {
    let mut cfg = read_config()?;
    fs::create_dir_all(STEP_DIR)?;
    let name = hostname(&cfg).unwrap_or_else(|error| {
        eprintln!("[robot-provisioner] Could not derive hostname: {error}");
        get(&cfg, "HOSTNAME_PREFIX", "robot").to_string()
    });
    let mut steps = StepTracker::new(BOOTSTRAP_PENDING);
    log_disk_usage("bootstrap");

    steps.run("hostname", &[], || {
        let name = hostname(&cfg)?;
        run("hostnamectl", &["set-hostname", &name])
    });
    steps.run("wifi-config", &[], || persist_wifi_config(&cfg));
    if enabled(&cfg, "ENABLE_UART") {
        steps.run("uart", &[], setup_uart);
    }
    if enabled(&cfg, "CAMERA_SUPPORT") {
        steps.run("camera", &[], setup_camera);
    }
    steps.run("user", &[], || {
        configure_user(&mut cfg)?;
        Ok(())
    });
    let mut queue_deps = vec!["hostname", "wifi-config", "user"];
    if enabled(&cfg, "ENABLE_UART") {
        queue_deps.push("uart");
    }
    if enabled(&cfg, "CAMERA_SUPPORT") {
        queue_deps.push("camera");
    }
    steps.run("queue-packages", &queue_deps, || {
        run("systemctl", &["daemon-reload"])?;
        run("systemctl", &["enable", "robot-packages.service"])?;
        // robot-packages.service is conditioned on this marker, so it must
        // exist before the service is started.
        write(
            Path::new(STATE_DIR).join("bootstrap-complete"),
            &format!("{name}\n"),
            0o644,
        )?;
        let started = run(
            "systemctl",
            &["start", "--no-block", "robot-packages.service"],
        );
        if started.is_err() {
            let _ = fs::remove_file(Path::new(STATE_DIR).join("bootstrap-complete"));
        }
        started
    });
    steps.finish()?;
    println!("[robot-provisioner] Bootstrap complete: {name}; package setup is queued");
    Ok(())
}

fn provision_packages() -> io::Result<()> {
    let mut cfg = read_config()?;
    fs::create_dir_all(STEP_DIR)?;
    let name = hostname(&cfg).unwrap_or_else(|error| {
        eprintln!("[robot-provisioner] Could not derive hostname: {error}");
        get(&cfg, "HOSTNAME_PREFIX", "robot").to_string()
    });
    let user = get(&cfg, "ROBOT_USER", "robot").to_string();
    let extra = get(&cfg, "EXTRA_PACKAGES", "")
        .split(',')
        .filter(|package| {
            !package.is_empty()
                && package
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-+._".contains(c))
        })
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut steps = StepTracker::new(PACKAGES_PENDING);
    log_disk_usage("package setup start");

    steps.run("network", &[], || {
        persist_wifi_config(&cfg)?;
        if Path::new("/etc/netplan").exists() {
            // Cloud-init's generated 50-cloud-init.yaml can define wlan0 as an
            // ethernet interface (especially on its fallback regeneration). That
            // conflicts with 99-robot-wifi.yaml, which defines wlan0 as wifi, and
            // makes netplan generate fail on every later boot. Remove the stale
            // cloud-init file once WiFi is configured and keep a small ethernet
            // fallback so wired-only robots still get an address.
            let wifi_count = get(&cfg, "WIFI_COUNT", "0")
                .parse::<usize>()
                .unwrap_or(0);
            if wifi_count > 0 {
                let _ = fs::remove_file("/etc/netplan/50-cloud-init.yaml");
                if Path::new("/sys/class/net/eth0").exists() {
                    write(
                        "/etc/netplan/97-robot-ethernet.yaml",
                        "network:\n  version: 2\n  ethernets:\n    eth0:\n      dhcp4: true\n      optional: true\n",
                        0o600,
                    )?;
                }
            }
            run("netplan", &["generate"])?;
            run("netplan", &["apply"])?;
        }
        expand_rootfs()?;
        wait_for_ubuntu_network()
    });
    // Bring up SSH before refreshing apt or joining Tailscale so the robot is
    // reachable locally as soon as networking is available. Only install the
    // small remote-access prerequisites from the base image's existing lists.
    steps.run("ssh", &[], || {
        let mut needed = Vec::new();
        if !package_installed("openssh-server") {
            needed.push("openssh-server");
        }
        if !package_installed("curl") {
            needed.push("curl");
        }
        if !package_installed("ca-certificates") {
            needed.push("ca-certificates");
        }
        if !needed.is_empty() {
            apt_install(&needed)?;
        }
        setup_ssh()
    });
    steps.run("apt-update", &[], || {
        clean_apt_state();
        apt(&["update"])
    });
    // Join the tailnet immediately after the apt refresh, before any large
    // package install or source build can fill the filesystem.
    steps.run("tailscale", &[], || tailscale(&mut cfg, &name));
    steps.run("base-packages", &[], || {
        apt_install(&[
            "curl",
            "ca-certificates",
            "sudo",
            "python3",
            "python3-venv",
            "git",
        ])
    });
    steps.run("ssh", &["base-packages"], setup_ssh);
    steps.run("pixi", &["base-packages"], install_pixi);

    if enabled(&cfg, "MAVLINK_ROUTER") {
        steps.run("mavlink-router", &[], || install_mavlink(&cfg));
    }
    if enabled(&cfg, "ROS_ENABLED") {
        steps.run("ros", &[], || install_ros(&cfg, &user));
        if enabled(&cfg, "OPENCR_SUPPORT") {
            steps.run("opencr", &["ros"], || setup_opencr(&user));
        }
        steps.run("bringup", &["ros"], || setup_bringup(&cfg, &user));
    }

    // Heavy optional groups go last so they cannot block Tailscale, SSH, or
    // the selected robot stack. Failed groups stay pending for the next run.
    if enabled(&cfg, "PACKAGE_DEVELOPER") {
        steps.run("developer-packages", &["apt-update"], || {
            apt_install(DEV_PACKAGES)
        });
    }
    if enabled(&cfg, "PACKAGE_PYTHON") {
        steps.run("python-packages", &["apt-update"], || {
            apt_install(PYTHON_PACKAGES)
        });
    }
    if enabled(&cfg, "PACKAGE_RESEARCH") {
        steps.run("research-packages", &["apt-update"], || {
            apt_install(RESEARCH_PACKAGES)
        });
    }
    if !extra.is_empty() {
        steps.run("extra-packages", &["apt-update"], || apt_install(&extra));
    }

    steps.finish()?;
    write(
        Path::new(STATE_DIR).join("packages-complete"),
        &format!("{name}\n"),
        0o644,
    )?;
    cleanup_seed();
    log_disk_usage("package setup complete");
    println!("[robot-provisioner] Package setup complete: {name}");
    Ok(())
}

fn main() {
    let command = std::env::args().nth(1);
    if command.as_deref() == Some("--flash-opencr") {
        if let Err(error) = flash_opencr() {
            eprintln!("[robot-provisioner] OpenCR flash failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let result = if command.as_deref() == Some("--packages") {
        provision_packages()
    } else {
        provision()
    };
    if let Err(error) = result {
        eprintln!("[robot-provisioner] ERROR: {error}");
        std::process::exit(1);
    }
}
