use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Span, Spans};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Terminal;

const RELEASE: &str = "24.04.5";
const IMAGE: &str = "ubuntu-24.04.5-preinstalled-server-arm64+raspi.img.xz";
const RELEASE_URL: &str = "https://cdimages.ubuntu.com/releases/24.04.5/release";

#[derive(Clone, Debug)]
struct Wifi {
    ssid: String,
    password: String,
}

#[derive(Clone, Debug)]
struct Config {
    profile: String,
    pi: String,
    robot_type: String,
    robot_model: String,
    hostname: String,
    user: String,
    robot_password: String,
    tailscale_key: String,
    tailscale_ssh: bool,
    developer: bool,
    python: bool,
    research: bool,
    ros: bool,
    ros_distro: String,
    ros_domain: u32,
    lds_model: String,
    camera: bool,
    opencr: bool,
    mavlink: bool,
    uart: bool,
    bringup: String,
    wifi: Vec<Wifi>,
    mavlink_device: String,
    mavlink_baud: u32,
    mavlink_udp_port: u16,
    extra_packages: Vec<String>,
    ssh_keys: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            profile: "uav".into(),
            pi: "5".into(),
            robot_type: "uav".into(),
            robot_model: "ardupilot".into(),
            hostname: "uav".into(),
            user: "robot".into(),
            robot_password: String::new(),
            tailscale_key: String::new(),
            tailscale_ssh: true,
            developer: true,
            python: true,
            research: true,
            ros: false,
            ros_distro: "jazzy".into(),
            ros_domain: 30,
            lds_model: "LDS-02".into(),
            camera: true,
            opencr: false,
            mavlink: true,
            uart: true,
            bringup: String::new(),
            wifi: Vec::new(),
            mavlink_device: "/dev/serial0".into(),
            mavlink_baud: 921600,
            mavlink_udp_port: 14550,
            extra_packages: Vec::new(),
            ssh_keys: Vec::new(),
        }
    }
}

impl Config {
    fn select_profile(&mut self, id: &str) {
        let wifi = self.wifi.clone();
        let key = self.tailscale_key.clone();
        let user = self.user.clone();
        let robot_password = self.robot_password.clone();
        let (kind, model, prefix, pi, ros, camera, opencr, mavlink, uart, bringup) = match id {
            "tb3_burger" => (
                "turtlebot3",
                "burger",
                "tb3",
                "4",
                true,
                true,
                true,
                false,
                true,
                "ros2 launch turtlebot3_bringup robot.launch.py",
            ),
            "tb3_waffle" => (
                "turtlebot3",
                "waffle",
                "tb3",
                "4",
                true,
                true,
                true,
                false,
                true,
                "ros2 launch turtlebot3_bringup robot.launch.py",
            ),
            "uav" => (
                "uav",
                "ardupilot",
                "uav",
                "5",
                false,
                true,
                false,
                true,
                true,
                "",
            ),
            "ugv" => (
                "ugv",
                "ardurover",
                "ugv",
                "5",
                false,
                true,
                false,
                true,
                true,
                "",
            ),
            _ => return,
        };
        self.profile = id.into();
        self.robot_type = kind.into();
        self.robot_model = model.into();
        self.hostname = prefix.into();
        self.pi = pi.into();
        self.ros = ros;
        self.camera = camera;
        self.opencr = opencr;
        self.mavlink = mavlink;
        self.uart = uart;
        self.bringup = bringup.into();
        self.ros_distro = "jazzy".into();
        self.ros_domain = 30;
        self.lds_model = "LDS-02".into();
        self.mavlink_device = "/dev/serial0".into();
        self.mavlink_baud = 921600;
        self.mavlink_udp_port = 14550;
        self.wifi = wifi;
        self.tailscale_key = key;
        self.user = user;
        self.robot_password = robot_password;
    }

    fn serialize(&self) -> String {
        let mut rows: Vec<(String, String)> = vec![
            ("PROFILE_ID".into(), self.profile.clone()),
            ("PI_MODEL".into(), self.pi.clone()),
            ("ROBOT_TYPE".into(), self.robot_type.clone()),
            ("ROBOT_MODEL".into(), self.robot_model.clone()),
            ("HOSTNAME_PREFIX".into(), self.hostname.clone()),
            ("ROBOT_USER".into(), self.user.clone()),
            (
                "ROBOT_PASSWORD_B64".into(),
                b64_encode(self.robot_password.as_bytes()),
            ),
            ("TAILSCALE_SSH".into(), bit(self.tailscale_ssh)),
            ("PACKAGE_DEVELOPER".into(), bit(self.developer)),
            ("PACKAGE_PYTHON".into(), bit(self.python)),
            ("PACKAGE_RESEARCH".into(), bit(self.research)),
            ("ROS_ENABLED".into(), bit(self.ros)),
            ("ROS_DISTRO".into(), self.ros_distro.clone()),
            ("ROS_DOMAIN_ID".into(), self.ros_domain.to_string()),
            ("LDS_MODEL".into(), self.lds_model.clone()),
            ("CAMERA_SUPPORT".into(), bit(self.camera)),
            ("OPENCR_SUPPORT".into(), bit(self.opencr)),
            ("MAVLINK_ROUTER".into(), bit(self.mavlink)),
            ("ENABLE_UART".into(), bit(self.uart)),
            ("MAVLINK_UART_DEVICE".into(), self.mavlink_device.clone()),
            ("MAVLINK_UART_BAUD".into(), self.mavlink_baud.to_string()),
            ("MAVLINK_UDP_PORT".into(), self.mavlink_udp_port.to_string()),
            ("BRINGUP_COMMAND".into(), self.bringup.clone()),
            ("WIFI_COUNT".into(), self.wifi.len().to_string()),
            (
                "TAILSCALE_AUTHKEY_B64".into(),
                b64_encode(self.tailscale_key.as_bytes()),
            ),
            ("EXTRA_PACKAGES".into(), self.extra_packages.join(",")),
            (
                "SSH_AUTHORIZED_KEYS_B64".into(),
                b64_encode(self.ssh_keys.join("\n").as_bytes()),
            ),
        ];
        for (i, network) in self.wifi.iter().enumerate() {
            rows.push((
                format!("WIFI_{i}_SSID_B64"),
                b64_encode(network.ssid.as_bytes()),
            ));
            rows.push((
                format!("WIFI_{i}_PASSWORD_B64"),
                b64_encode(network.password.as_bytes()),
            ));
        }
        rows.into_iter()
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect()
    }

    fn parse(input: &str) -> Self {
        let mut c = Config::default();
        let mut kv = std::collections::HashMap::new();
        for line in input.lines() {
            if let Some((k, v)) = line.split_once('=') {
                kv.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        let get = |key: &str| kv.get(key).map(String::as_str).unwrap_or("");
        macro_rules! string_field {
            ($field:ident, $key:literal) => {
                if !get($key).is_empty() {
                    c.$field = get($key).into();
                }
            };
        }
        string_field!(profile, "PROFILE_ID");
        string_field!(pi, "PI_MODEL");
        string_field!(robot_type, "ROBOT_TYPE");
        string_field!(robot_model, "ROBOT_MODEL");
        string_field!(hostname, "HOSTNAME_PREFIX");
        string_field!(user, "ROBOT_USER");
        string_field!(ros_distro, "ROS_DISTRO");
        string_field!(lds_model, "LDS_MODEL");
        string_field!(bringup, "BRINGUP_COMMAND");
        string_field!(mavlink_device, "MAVLINK_UART_DEVICE");
        c.tailscale_ssh = get("TAILSCALE_SSH") == "1";
        c.developer = get("PACKAGE_DEVELOPER") == "1";
        c.python = get("PACKAGE_PYTHON") == "1";
        c.research = get("PACKAGE_RESEARCH") == "1";
        c.ros = get("ROS_ENABLED") == "1";
        c.camera = get("CAMERA_SUPPORT") == "1";
        c.opencr = get("OPENCR_SUPPORT") == "1";
        c.mavlink = get("MAVLINK_ROUTER") == "1";
        c.uart = get("ENABLE_UART") == "1";
        c.ros_domain = get("ROS_DOMAIN_ID").parse().unwrap_or(30);
        c.mavlink_baud = get("MAVLINK_UART_BAUD").parse().unwrap_or(921600);
        c.mavlink_udp_port = get("MAVLINK_UDP_PORT").parse().unwrap_or(14550);
        c.tailscale_key = b64_decode(get("TAILSCALE_AUTHKEY_B64"))
            .and_then(|v| String::from_utf8(v).ok())
            .unwrap_or_default();
        c.robot_password = b64_decode(get("ROBOT_PASSWORD_B64"))
            .and_then(|v| String::from_utf8(v).ok())
            .unwrap_or_default();
        c.extra_packages = get("EXTRA_PACKAGES")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        c.ssh_keys = b64_decode(get("SSH_AUTHORIZED_KEYS_B64"))
            .and_then(|v| String::from_utf8(v).ok())
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        let count = get("WIFI_COUNT").parse::<usize>().unwrap_or(0).min(8);
        for i in 0..count {
            let ssid = b64_decode(get(&format!("WIFI_{i}_SSID_B64")))
                .and_then(|v| String::from_utf8(v).ok())
                .unwrap_or_default();
            let password = b64_decode(get(&format!("WIFI_{i}_PASSWORD_B64")))
                .and_then(|v| String::from_utf8(v).ok())
                .unwrap_or_default();
            c.wifi.push(Wifi { ssid, password });
        }
        c
    }
}

fn bit(value: bool) -> String {
    if value { "1" } else { "0" }.into()
}

fn b64_encode(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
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

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}
fn legacy_config_path() -> PathBuf {
    root().join("configs/private/robot-config.env.age")
}
fn config_store_path() -> PathBuf {
    root().join("configs/private/robot-configs")
}

fn age_not_found(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::NotFound {
        io::Error::new(
            io::ErrorKind::NotFound,
            "the `age` executable is missing; install age, then retry saving",
        )
    } else {
        error
    }
}

fn ssh_identity_paths() -> io::Result<(PathBuf, PathBuf)> {
    let private = if let Some(path) = std::env::var_os("ROBOT_IMAGE_SSH_KEY") {
        PathBuf::from(path)
    } else {
        let home = std::env::var_os("HOME").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "HOME is not set; set ROBOT_IMAGE_SSH_KEY",
            )
        })?;
        let ssh = PathBuf::from(home).join(".ssh");
        ["id_ed25519", "id_rsa"]
            .iter()
            .map(|name| ssh.join(name))
            .find(|path| path.is_file())
            .ok_or_else(|| io::Error::new(
                io::ErrorKind::NotFound,
                "No SSH private key found. Create one with `ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519`, or set ROBOT_IMAGE_SSH_KEY.",
            ))?
    };
    let public = PathBuf::from(format!("{}.pub", private.display()));
    if !private.is_file() || !public.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "SSH key pair not found at {} and {}",
                private.display(),
                public.display()
            ),
        ));
    }
    Ok((private, public))
}

fn decrypt_config_file(path: &Path) -> io::Result<Config> {
    let (identity, _) = ssh_identity_paths()?;
    let output = Command::new("age")
        .args(["-d", "-i"])
        .arg(identity)
        .arg(path)
        .output()
        .map_err(age_not_found)?;
    if !output.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "Could not decrypt config with the selected SSH key. Older passphrase-encrypted configs cannot be opened with this key.",
        ));
    }
    Ok(Config::parse(&String::from_utf8_lossy(&output.stdout)))
}

fn load_config() -> io::Result<Config> {
    // Configs are selected explicitly from the TUI's stored-config list.
    // Starting with defaults avoids blocking startup on an unavailable key.
    Ok(Config::default())
}

fn stored_configs() -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    let dir = config_store_path();
    if dir.exists() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("age") {
                if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                    names.push(name.to_string());
                }
            }
        }
    }
    if legacy_config_path().exists() {
        names.push("legacy".into());
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn load_named_config(name: &str) -> io::Result<Config> {
    let path = if name == "legacy" {
        legacy_config_path()
    } else {
        config_store_path().join(format!("{name}.age"))
    };
    decrypt_config_file(&path)
}

fn safe_config_name(name: &str) -> io::Result<String> {
    let safe_name: String = name
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else if ch.is_whitespace() {
                '-'
            } else {
                '\0'
            }
        })
        .collect();
    if safe_name.is_empty() || safe_name.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Config name may use letters, numbers, spaces, '-' and '_' only",
        ));
    }
    Ok(safe_name)
}

fn save_config(config: &Config, name: &str) -> io::Result<()> {
    let safe_name = safe_config_name(name)?;
    let dir = config_store_path();
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{safe_name}.age"));
    let tmp = path.with_extension("age.tmp");
    let (_, recipient) = ssh_identity_paths()?;
    let mut child = Command::new("age")
        .args(["-R"])
        .arg(recipient)
        .arg("-o")
        .arg(&tmp)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(age_not_found)?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(config.serialize().as_bytes())?;
    let status = child.wait()?;
    if !status.success() {
        let _ = fs::remove_file(&tmp);
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "age encryption failed",
        ));
    }
    fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    fs::rename(tmp, path)
}

const PROFILES: &[(&str, (&str, &str, &str, &str, bool, bool, bool, bool))] = &[
    (
        "tb3_burger",
        (
            "TurtleBot3 Burger",
            "turtlebot3",
            "burger",
            "tb3",
            true,
            true,
            true,
            false,
        ),
    ),
    (
        "tb3_waffle",
        (
            "TurtleBot3 Waffle",
            "turtlebot3",
            "waffle",
            "tb3",
            true,
            true,
            true,
            false,
        ),
    ),
    (
        "uav",
        (
            "UAV (ArduPilot)",
            "uav",
            "ardupilot",
            "uav",
            false,
            false,
            true,
            true,
        ),
    ),
    (
        "ugv",
        (
            "UGV (ArduRover)",
            "ugv",
            "ardurover",
            "ugv",
            false,
            false,
            true,
            true,
        ),
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Profile,
    Pi,
    User,
    RobotPassword,
    WifiAdd,
    WifiRemove,
    Tailscale,
    TailscaleSsh,
    Developer,
    Python,
    Research,
    Packages,
    Camera,
    Opencr,
    Mavlink,
    Uart,
    Device,
    Baud,
    Port,
    ConfigName,
}
struct Row {
    field: Field,
    label: String,
    value: String,
}
enum Dialog {
    Text {
        field: Field,
        value: String,
    },
    Wifi {
        ssid: String,
        password: String,
        password_focus: bool,
    },
    Load {
        names: Vec<String>,
        selected: usize,
    },
}
struct Ui {
    config: Config,
    config_name: Option<String>,
    selected: usize,
    dialog: Option<Dialog>,
    status: String,
    building: bool,
    log: Vec<String>,
}

fn rows(c: &Config) -> Vec<Row> {
    let profile = PROFILES
        .iter()
        .find(|(id, _)| *id == c.profile)
        .map(|(_, p)| p.0)
        .unwrap_or("Choose profile");
    let mut r = vec![
        Row {
            field: Field::Profile,
            label: "Robot profile".into(),
            value: profile.into(),
        },
        Row {
            field: Field::Pi,
            label: "Raspberry Pi".into(),
            value: format!("Pi {}", c.pi),
        },
        Row {
            field: Field::User,
            label: "Robot account".into(),
            value: c.user.clone(),
        },
        Row {
            field: Field::RobotPassword,
            label: "Robot login password".into(),
            value: if c.robot_password.is_empty() {
                "not set".into()
            } else {
                "•••••••• (set)".into()
            },
        },
        Row {
            field: Field::WifiAdd,
            label: "WiFi networks".into(),
            value: format!("{} configured · add", c.wifi.len()),
        },
    ];
    for (i, w) in c.wifi.iter().enumerate() {
        r.push(Row {
            field: Field::WifiRemove,
            label: format!("  Remove WiFi {}", i + 1),
            value: format!(
                "{} · password {}",
                w.ssid,
                if w.password.is_empty() {
                    "missing"
                } else {
                    "saved"
                }
            ),
        });
    }
    r.extend([
        Row {
            field: Field::Tailscale,
            label: "Reusable Tailscale auth key".into(),
            value: if c.tailscale_key.is_empty() {
                "not set".into()
            } else {
                "•••••••• (set)".into()
            },
        },
        Row {
            field: Field::TailscaleSsh,
            label: "Tailscale SSH".into(),
            value: enabled(c.tailscale_ssh),
        },
        Row {
            field: Field::Developer,
            label: "Developer packages".into(),
            value: enabled(c.developer),
        },
        Row {
            field: Field::Python,
            label: "Python packages".into(),
            value: enabled(c.python),
        },
        Row {
            field: Field::Research,
            label: "Research packages".into(),
            value: enabled(c.research),
        },
        Row {
            field: Field::Packages,
            label: "Extra apt packages".into(),
            value: if c.extra_packages.is_empty() {
                "none".into()
            } else {
                c.extra_packages.join(", ")
            },
        },
        Row {
            field: Field::Camera,
            label: "Camera support".into(),
            value: enabled(c.camera),
        },
    ]);
    if c.ros {
        r.push(Row {
            field: Field::Opencr,
            label: "OpenCR firmware".into(),
            value: enabled(c.opencr),
        });
    }
    if c.profile == "uav" || c.profile == "ugv" {
        r.extend([
            Row {
                field: Field::Mavlink,
                label: "MAVLink Router".into(),
                value: enabled(c.mavlink),
            },
            Row {
                field: Field::Uart,
                label: "UART enabled".into(),
                value: enabled(c.uart),
            },
            Row {
                field: Field::Device,
                label: "MAVLink UART device".into(),
                value: c.mavlink_device.clone(),
            },
            Row {
                field: Field::Baud,
                label: "UART baud".into(),
                value: c.mavlink_baud.to_string(),
            },
            Row {
                field: Field::Port,
                label: "MAVLink UDP port".into(),
                value: c.mavlink_udp_port.to_string(),
            },
        ]);
    }
    r
}
fn enabled(v: bool) -> String {
    if v { "Enabled" } else { "Disabled" }.into()
}
fn profile_index(c: &Config) -> usize {
    PROFILES
        .iter()
        .position(|(id, _)| *id == c.profile)
        .unwrap_or(0)
}
fn render(f: &mut ratatui::Frame<CrosstermBackend<io::Stdout>>, ui: &Ui) {
    let size = f.size();
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(3),
        ])
        .split(size);
    let header = Paragraph::new(vec![Spans::from(vec![
        Span::styled(
            " ROBOT FLEET IMAGE BUILDER ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("Ubuntu Server 24.04 · ROS 2 Jazzy"),
    ])])
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" File based provisioner "),
    );
    f.render_widget(header, outer[0]);
    let main = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(65), Constraint::Percentage(35)])
        .split(outer[1]);
    let rows = rows(&ui.config);
    let items: Vec<ListItem> = rows
        .iter()
        .map(|r| {
            ListItem::new(Spans::from(vec![
                Span::styled(
                    format!("{:<29}", r.label),
                    Style::default().fg(Color::White),
                ),
                Span::styled(&r.value, Style::default().fg(Color::Cyan)),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    if !rows.is_empty() {
        state.select(Some(ui.selected.min(rows.len() - 1)));
    }
    f.render_stateful_widget(
        List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Configuration "),
            )
            .highlight_style(
                Style::default()
                    .bg(Color::Blue)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("› "),
        main[0],
        &mut state,
    );
    let profile = PROFILES[profile_index(&ui.config)].1 .0;
    let info=format!("Profile: {profile}\nPi model: {}\n\nFirst boot configures WiFi, derives a unique hostname from the wlan MAC address, brings up SSH, refreshes apt metadata, joins Tailscale using that hostname, then installs the selected robot stack.\n\nImage output: ./output\n\n{}",ui.config.pi,ui.status);
    f.render_widget(
        Paragraph::new(info).wrap(Wrap { trim: true }).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Image and provision "),
        ),
        main[1],
    );
    f.render_widget(
        Paragraph::new(
            "↑/↓ navigate  Enter edit  Space toggle  a WiFi  s save  l load  b build  q quit",
        )
        .alignment(Alignment::Center)
        .block(Block::default().borders(Borders::ALL)),
        outer[2],
    );
    if let Some(dialog) = &ui.dialog {
        let dialog_height = match dialog {
            Dialog::Load { names, .. } => (names.len() as u16 + 4)
                .min(size.height.saturating_sub(2))
                .max(6),
            _ => 7.min(size.height),
        };
        let area = Rect {
            x: size.width / 6,
            y: size.height.saturating_sub(dialog_height) / 2,
            width: size.width * 2 / 3,
            height: dialog_height,
        };
        f.render_widget(Clear, area);
        let (title, value) = match dialog {
            Dialog::Text { field, value } => (
                match field {
                    Field::Tailscale => "Reusable Tailscale auth key",
                    Field::User => "Robot account",
                    Field::RobotPassword => "Robot login password",
                    Field::Packages => "Extra packages, comma separated",
                    Field::Device => "MAVLink UART device",
                    Field::Baud => "UART baud",
                    Field::Port => "MAVLink UDP port",
                    Field::ConfigName => "Save config as",
                    _ => "Edit value",
                },
                if *field == Field::Tailscale || *field == Field::RobotPassword {
                    "•".repeat(value.len())
                } else {
                    value.clone()
                },
            ),
            Dialog::Wifi {
                ssid,
                password,
                password_focus,
            } => (
                "Add WiFi · Tab switches field",
                format!(
                    "SSID: {}{}\nPassword: {}{}",
                    ssid,
                    if !password_focus { "  ←" } else { "" },
                    "•".repeat(password.len()),
                    if *password_focus { "  ←" } else { "" }
                ),
            ),
            Dialog::Load { names, selected } => (
                "Load saved config · ↑/↓ then Enter",
                if names.is_empty() {
                    "No saved configs yet. Press s to save one.".into()
                } else {
                    names
                        .iter()
                        .enumerate()
                        .map(|(i, name)| {
                            format!("{} {name}", if i == *selected { "›" } else { " " })
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                },
            ),
        };
        let p = Paragraph::new(format!("{value}\n\nEnter: accept · Esc: cancel"))
            .block(Block::default().borders(Borders::ALL).title(title));
        f.render_widget(p, area);
    }
}
fn apply_text(c: &mut Config, field: Field, value: String) {
    match field {
        Field::User => c.user = value,
        Field::RobotPassword => c.robot_password = value,
        Field::Tailscale => c.tailscale_key = value,
        Field::Packages => {
            c.extra_packages = value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        }
        Field::Device => c.mavlink_device = value,
        Field::Baud => {
            if let Ok(v) = value.parse() {
                c.mavlink_baud = v
            }
        }
        Field::Port => {
            if let Ok(v) = value.parse() {
                c.mavlink_udp_port = v
            }
        }
        _ => {}
    }
}
fn suspend_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    Ok(())
}
fn resume_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    enable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        EnterAlternateScreen,
        EnableMouseCapture
    )?;
    terminal.clear()?;
    Ok(())
}
fn run_tui(config: Config) -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let mut ui = Ui {
        config,
        config_name: None,
        selected: 0,
        dialog: None,
        status: "Ready · named encrypted configs are stored under configs/private/robot-configs"
            .into(),
        building: false,
        log: Vec::new(),
    };
    let (tx, rx) = mpsc::channel();
    let result = (|| -> io::Result<()> {
        loop {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    BuildMsg::Progress(line) => {
                        ui.status = line.clone();
                        ui.log.push(line);
                        if ui.log.len() > 8 {
                            ui.log.remove(0);
                        }
                    }
                    BuildMsg::Finished(result) => {
                        ui.building = false;
                        ui.status = match result {
                            Ok(path) => format!("Image ready: {}", path.display()),
                            Err(e) => format!("Build failed: {e} · see output/build.log"),
                        };
                    }
                }
            }
            terminal.draw(|f| render(f, &ui))?;
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if let Some(dialog) = ui.dialog.take() {
                match dialog {
                    Dialog::Text { field, mut value } => match key.code {
                        KeyCode::Esc => {}
                        KeyCode::Enter if field == Field::ConfigName => {
                            suspend_terminal(&mut terminal)?;
                            let saved = save_config(&ui.config, &value);
                            resume_terminal(&mut terminal)?;
                            match saved {
                                Ok(()) => {
                                    ui.config_name =
                                        Some(value.trim().to_ascii_lowercase().replace(' ', "-"));
                                    ui.status = format!(
                                        "Saved encrypted config: {}",
                                        ui.config_name.as_deref().unwrap_or("")
                                    );
                                }
                                Err(e) => ui.status = format!("Save failed: {e}"),
                            }
                        }
                        KeyCode::Enter => apply_text(&mut ui.config, field, value),
                        KeyCode::Backspace => {
                            value.pop();
                            ui.dialog = Some(Dialog::Text { field, value });
                        }
                        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                            value.push(ch);
                            ui.dialog = Some(Dialog::Text { field, value });
                        }
                        _ => ui.dialog = Some(Dialog::Text { field, value }),
                    },
                    Dialog::Wifi {
                        mut ssid,
                        mut password,
                        mut password_focus,
                    } => match key.code {
                        KeyCode::Esc => {}
                        KeyCode::Tab => {
                            password_focus = !password_focus;
                            ui.dialog = Some(Dialog::Wifi {
                                ssid,
                                password,
                                password_focus,
                            });
                        }
                        KeyCode::Enter if !password_focus => {
                            password_focus = true;
                            ui.dialog = Some(Dialog::Wifi {
                                ssid,
                                password,
                                password_focus,
                            });
                        }
                        KeyCode::Enter => {
                            if !ssid.trim().is_empty() {
                                ui.config.wifi.push(Wifi { ssid, password });
                            }
                        }
                        KeyCode::Backspace => {
                            if password_focus {
                                password.pop();
                            } else {
                                ssid.pop();
                            }
                            ui.dialog = Some(Dialog::Wifi {
                                ssid,
                                password,
                                password_focus,
                            });
                        }
                        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                            if password_focus {
                                password.push(ch);
                            } else {
                                ssid.push(ch);
                            }
                            ui.dialog = Some(Dialog::Wifi {
                                ssid,
                                password,
                                password_focus,
                            });
                        }
                        _ => {
                            ui.dialog = Some(Dialog::Wifi {
                                ssid,
                                password,
                                password_focus,
                            })
                        }
                    },
                    Dialog::Load {
                        names,
                        mut selected,
                    } => match key.code {
                        KeyCode::Esc => {}
                        KeyCode::Up => {
                            selected = selected.saturating_sub(1);
                            ui.dialog = Some(Dialog::Load { names, selected });
                        }
                        KeyCode::Down => {
                            selected = (selected + 1).min(names.len().saturating_sub(1));
                            ui.dialog = Some(Dialog::Load { names, selected });
                        }
                        KeyCode::Enter if !names.is_empty() => {
                            let name = names[selected.min(names.len() - 1)].clone();
                            suspend_terminal(&mut terminal)?;
                            let loaded = load_named_config(&name);
                            resume_terminal(&mut terminal)?;
                            match loaded {
                                Ok(config) => {
                                    ui.config = config;
                                    ui.config_name = Some(name.clone());
                                    ui.selected = 0;
                                    ui.status = format!("Loaded config: {name}");
                                }
                                Err(e) => ui.status = format!("Load failed: {e}"),
                            }
                        }
                        _ => ui.dialog = Some(Dialog::Load { names, selected }),
                    },
                }
                continue;
            }
            let current_rows = rows(&ui.config);
            match key.code {
                KeyCode::Char('q') if !ui.building => break,
                KeyCode::Up => ui.selected = ui.selected.saturating_sub(1),
                KeyCode::Down => {
                    ui.selected = (ui.selected + 1).min(current_rows.len().saturating_sub(1))
                }
                KeyCode::Char('s') if !ui.building => {
                    ui.dialog = Some(Dialog::Text {
                        field: Field::ConfigName,
                        value: ui
                            .config_name
                            .clone()
                            .unwrap_or_else(|| ui.config.profile.clone()),
                    });
                }
                KeyCode::Char('l') if !ui.building => match stored_configs() {
                    Ok(names) => ui.dialog = Some(Dialog::Load { names, selected: 0 }),
                    Err(e) => ui.status = format!("Could not list saved configs: {e}"),
                },
                KeyCode::Char('b') if !ui.building => {
                    if let Err(e) = validate(&ui.config) {
                        ui.status = e.to_string();
                        continue;
                    }
                    suspend_terminal(&mut terminal)?;
                    let name = ui
                        .config_name
                        .clone()
                        .unwrap_or_else(|| ui.config.profile.clone());
                    let saved = save_config(&ui.config, &name);
                    resume_terminal(&mut terminal)?;
                    if let Err(e) = saved {
                        ui.status = format!("Save failed: {e}");
                        continue;
                    }
                    ui.config_name = Some(name.clone());
                    ui.building = true;
                    ui.status = "Build started".into();
                    let c = ui.config.clone();
                    let sender = tx.clone();
                    thread::spawn(move || {
                        let result = build_image(&c, &name, |line| {
                            let _ = sender.send(BuildMsg::Progress(line));
                        })
                        .map_err(|e| format!("{e} · see output/{name}/build.log"));
                        let _ = sender.send(BuildMsg::Finished(result));
                    });
                }
                KeyCode::Char('a') if !ui.building => {
                    ui.dialog = Some(Dialog::Wifi {
                        ssid: String::new(),
                        password: String::new(),
                        password_focus: false,
                    })
                }
                KeyCode::Char('d') if !ui.building => {
                    if let Some(pos) = current_rows.get(ui.selected).and_then(|r| {
                        if r.field == Field::WifiRemove {
                            Some(ui.selected.saturating_sub(4))
                        } else {
                            None
                        }
                    }) {
                        if pos < ui.config.wifi.len() {
                            ui.config.wifi.remove(pos);
                            ui.selected = ui.selected.min(rows(&ui.config).len().saturating_sub(1));
                        }
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') if !ui.building => {
                    if let Some(row) = current_rows.get(ui.selected) {
                        match row.field {
                            Field::Profile => ui.config.select_profile(
                                PROFILES[(profile_index(&ui.config) + 1) % PROFILES.len()].0,
                            ),
                            Field::Pi => {
                                ui.config.pi = if ui.config.pi == "4" { "5" } else { "4" }.into()
                            }
                            Field::TailscaleSsh => {
                                ui.config.tailscale_ssh = !ui.config.tailscale_ssh
                            }
                            Field::Developer => ui.config.developer = !ui.config.developer,
                            Field::Python => ui.config.python = !ui.config.python,
                            Field::Research => ui.config.research = !ui.config.research,
                            Field::Camera => ui.config.camera = !ui.config.camera,
                            Field::Opencr => ui.config.opencr = !ui.config.opencr,
                            Field::Mavlink => ui.config.mavlink = !ui.config.mavlink,
                            Field::Uart => ui.config.uart = !ui.config.uart,
                            Field::User
                            | Field::RobotPassword
                            | Field::Tailscale
                            | Field::Packages
                            | Field::Device
                            | Field::Baud
                            | Field::Port => {
                                let value = match row.field {
                                    Field::User => ui.config.user.clone(),
                                    Field::RobotPassword => ui.config.robot_password.clone(),
                                    Field::Tailscale => ui.config.tailscale_key.clone(),
                                    Field::Packages => ui.config.extra_packages.join(", "),
                                    Field::Device => ui.config.mavlink_device.clone(),
                                    Field::Baud => ui.config.mavlink_baud.to_string(),
                                    Field::Port => ui.config.mavlink_udp_port.to_string(),
                                    _ => String::new(),
                                };
                                ui.dialog = Some(Dialog::Text {
                                    field: row.field,
                                    value,
                                });
                            }
                            Field::WifiAdd => {
                                ui.dialog = Some(Dialog::Wifi {
                                    ssid: String::new(),
                                    password: String::new(),
                                    password_focus: false,
                                })
                            }
                            Field::WifiRemove => {
                                if key.code == KeyCode::Char(' ') {
                                    let pos = ui.selected.saturating_sub(4);
                                    if pos < ui.config.wifi.len() {
                                        ui.config.wifi.remove(pos);
                                    }
                                }
                            }
                            Field::ConfigName => {}
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    })();
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    result
}
enum BuildMsg {
    Progress(String),
    Finished(Result<PathBuf, String>),
}

fn validate(c: &Config) -> io::Result<()> {
    if !PROFILES.iter().any(|(id, _)| *id == c.profile.as_str()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a robot profile",
        ));
    }
    if c.pi != "4" && c.pi != "5" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose Raspberry Pi 4 or 5",
        ));
    }
    if c.wifi.is_empty()
        || c.wifi
            .iter()
            .any(|w| w.ssid.is_empty() || w.password.is_empty())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Add WiFi credentials for unattended boot",
        ));
    }
    if c.tailscale_key.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Set the reusable Tailscale auth key",
        ));
    }
    if c.user.is_empty()
        || !c
            .user
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Robot account name may contain only letters, digits, '_' and '-'",
        ));
    }
    if c.robot_password.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Set a robot login password",
        ));
    }
    if c.robot_password.contains([':', '\n', '\r']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Robot password cannot contain ':', newline, or carriage return",
        ));
    }
    if c.mavlink
        && (!c.mavlink_device.starts_with("/dev/")
            || !c
                .mavlink_device
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "/_-".contains(ch)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "MAVLink UART device must be a /dev path",
        ));
    }
    if c.mavlink && (c.mavlink_baud == 0 || c.mavlink_udp_port == 0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "MAVLink baud and UDP port must be nonzero",
        ));
    }
    Ok(())
}

fn run_logged(command: &mut Command, log: &mut fs::File) -> io::Result<Vec<u8>> {
    writeln!(log, "$ {command:?}")?;
    log.flush()?;
    let output = command.output()?;
    if !output.stdout.is_empty() {
        log.write_all(&output.stdout)?;
    }
    if !output.stderr.is_empty() {
        log.write_all(&output.stderr)?;
    }
    log.flush()?;
    if !output.status.success() {
        let error = io::Error::new(
            io::ErrorKind::Other,
            format!(
                "Command failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        );
        writeln!(log, "BUILD ERROR: {error}")?;
        return Err(error);
    }
    Ok(output.stdout)
}

fn build_image<F: FnMut(String)>(
    c: &Config,
    config_name: &str,
    mut progress: F,
) -> io::Result<PathBuf> {
    let root = root();
    let downloads = root.join("downloads");
    let output = root.join("output");
    fs::create_dir_all(&downloads)?;
    fs::create_dir_all(&output)?;
    let output_dir = output.join(safe_config_name(config_name)?);
    fs::create_dir_all(&output_dir)?;
    let log_path = output_dir.join("build.log");
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    writeln!(
        log,
        "\n=== Build started: profile={} Pi {} ===",
        c.profile, c.pi
    )?;
    writeln!(log, "Build log: {}", log_path.display())?;
    progress(format!("Build log: {}", log_path.display()));
    let archive = downloads.join(IMAGE);
    let sums_url = format!("{RELEASE_URL}/SHA256SUMS");
    progress("Fetching Ubuntu image checksums…".into());
    let sums_cache = downloads.join("SHA256SUMS");
    let sums = match Command::new("curl")
        .args(["-fsSL", sums_url.as_str()])
        .output()
    {
        Ok(response) if response.status.success() => {
            writeln!(log, "$ curl -fsSL {sums_url}")?;
            log.write_all(&response.stdout)?;
            if !response.stderr.is_empty() {
                log.write_all(&response.stderr)?;
            }
            fs::write(&sums_cache, &response.stdout)?;
            response.stdout
        }
        result => {
            if sums_cache.exists() {
                writeln!(log, "Ubuntu checksum fetch failed; using cached SHA256SUMS")?;
                fs::read(&sums_cache)?
            } else {
                let detail = match result {
                    Ok(response) => String::from_utf8_lossy(&response.stderr).trim().to_string(),
                    Err(error) => error.to_string(),
                };
                let error = io::Error::new(
                    io::ErrorKind::Other,
                    format!("could not fetch Ubuntu SHA256SUMS: {detail}"),
                );
                writeln!(log, "BUILD ERROR: {error}")?;
                return Err(error);
            }
        }
    };
    let expected = String::from_utf8_lossy(&sums)
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let hash = fields.next()?;
            let file = fields.next()?.trim_start_matches('*');
            if file == IMAGE {
                Some(hash.to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Ubuntu SHA256SUMS has no entry for the Pi Server image",
            )
        })?;
    if !archive.exists() {
        let message = format!("Downloading Ubuntu {RELEASE} Server image…");
        writeln!(log, "\n{message}")?;
        progress(message);
        let output = Command::new("curl")
            .args(["-fLsS", "-o"])
            .arg(&archive)
            .arg(format!("{RELEASE_URL}/{IMAGE}"))
            .output()
            .map_err(|e| {
                let _ = writeln!(log, "Failed to start curl: {e}");
                e
            })?;
        if !output.stdout.is_empty() {
            log.write_all(&output.stdout)?;
        }
        if !output.stderr.is_empty() {
            log.write_all(&output.stderr)?;
        }
        log.flush()?;
        if !output.status.success() {
            let error = io::Error::new(
                io::ErrorKind::Other,
                format!(
                    "Ubuntu image download failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                ),
            );
            writeln!(log, "BUILD ERROR: {error}")?;
            return Err(error);
        }
    }
    writeln!(log, "\nVerifying image checksum for {}", archive.display())?;
    let digest_bytes = run_logged(Command::new("sha256sum").arg(&archive), &mut log)?;
    let digest = String::from_utf8_lossy(&digest_bytes);
    if digest.split_whitespace().next() != Some(expected.as_str()) {
        fs::remove_file(&archive)?;
        let error = io::Error::new(io::ErrorKind::InvalidData, "Ubuntu image checksum mismatch");
        writeln!(log, "BUILD ERROR: {error}")?;
        return Err(error);
    }

    let agent_manifest = root.join("tools/file-based-provisioner/provisioner/Cargo.toml");
    let mut cargo = Command::new("cargo");
    cargo
        .args(["build", "--manifest-path"])
        .arg(&agent_manifest)
        .args(["--target", "aarch64-unknown-linux-gnu", "--release"]);
    let linker = if Command::new("aarch64-linux-gnu-gcc")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        writeln!(log, "Using linker: aarch64-linux-gnu-gcc")?;
        "aarch64-linux-gnu-gcc".to_string()
    } else if Command::new("zig")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        let wrapper = root.join("tools/file-based-provisioner/target/aarch64-zig-linker");
        fs::write(
            &wrapper,
            "#!/usr/bin/env bash\nargs=()\nfor arg in \"$@\"; do\n  [[ \"$arg\" == \"-Wl,--fix-cortex-a53-843419\" ]] && continue\n  args+=(\"$arg\")\ndone\nexec zig cc -target aarch64-linux-gnu \"${args[@]}\"\n",
        )?;
        fs::set_permissions(
            &wrapper,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )?;
        writeln!(log, "Using linker: zig cc -target aarch64-linux-gnu")?;
        wrapper.display().to_string()
    } else {
        let error = io::Error::new(
            io::ErrorKind::NotFound,
            "ARM64 cross linker missing; install aarch64-linux-gnu-gcc or Zig",
        );
        writeln!(log, "BUILD ERROR: {error}")?;
        return Err(error);
    };
    cargo.env("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER", linker);
    let zig_cache = root.join("tools/file-based-provisioner/target/zig-cache");
    fs::create_dir_all(&zig_cache)?;
    cargo
        .env("ZIG_GLOBAL_CACHE_DIR", &zig_cache)
        .env("ZIG_LOCAL_CACHE_DIR", &zig_cache);
    writeln!(log, "\nCross-compiling Rust provisioner for aarch64…")?;
    progress("Cross-compiling the Rust provisioner for Raspberry Pi arm64…".into());
    run_logged(&mut cargo, &mut log)?;
    let agent = root.join(
        "tools/file-based-provisioner/target/aarch64-unknown-linux-gnu/release/robot-provisioner",
    );
    let filename = format!("robot-ubuntu-{RELEASE}-pi{}-{}.img", c.pi, c.profile);
    let dest = output_dir.join(filename);
    writeln!(log, "\nExpanding image archive {}", archive.display())?;
    progress("Expanding Ubuntu image and injecting cloud-init files…".into());
    let mut raw = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&dest)?;
    let mut xz = Command::new("xz")
        .args(["-dc"])
        .arg(&archive)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    io::copy(&mut xz.stdout.take().unwrap(), &mut raw)?;
    let xz_output = xz.wait_with_output()?;
    if !xz_output.stderr.is_empty() {
        log.write_all(&xz_output.stderr)?;
    }
    if !xz_output.status.success() {
        fs::remove_file(&dest)?;
        let error = io::Error::new(
            io::ErrorKind::Other,
            format!(
                "xz failed to expand Ubuntu image: {}",
                String::from_utf8_lossy(&xz_output.stderr).trim()
            ),
        );
        writeln!(log, "BUILD ERROR: {error}")?;
        return Err(error);
    }
    let config_data = c.serialize();
    let agent_data = fs::read(agent)?;
    let user_data = cloud_user_data(&config_data, &agent_data, c);
    let meta_data = format!(
        "instance-id: robot-{}\nlocal-hostname: robot-firstboot\n",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    );
    let network = cloud_network_config(&c.wifi);
    let table_bytes = run_logged(Command::new("sfdisk").args(["--json"]).arg(&dest), &mut log)?;
    let table = String::from_utf8_lossy(&table_bytes);
    let start = table
        .split("\"start\"")
        .nth(1)
        .and_then(|s| s.split(':').nth(1))
        .and_then(|s| s.trim().split(|ch: char| !ch.is_ascii_digit()).next())
        .and_then(|n| n.parse::<u64>().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Could not find boot partition offset",
            )
        })?;
    let sector = table
        .split("\"sectorsize\"")
        .nth(1)
        .and_then(|s| s.split(':').nth(1))
        .and_then(|s| s.trim().split(|ch: char| !ch.is_ascii_digit()).next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(512);
    let offset = start * sector;
    let temp = std::env::temp_dir().join(format!("robot-seed-{}", std::process::id()));
    fs::create_dir_all(&temp)?;
    fs::set_permissions(&temp, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    for (name, body) in [
        ("user-data", user_data),
        ("meta-data", meta_data),
        ("network-config", network),
    ] {
        let source = temp.join(name);
        let mut seed_file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&source)?;
        seed_file.write_all(body.as_bytes())?;
        run_logged(
            Command::new("mcopy")
                .args(["-o", "-i"])
                .arg(format!("{}@@{}", dest.display(), offset))
                .arg(&source)
                .arg(format!("::/{name}")),
            &mut log,
        )?;
    }
    fs::remove_dir_all(temp)?;
    let stale_bmap = PathBuf::from(format!("{}.bmap", dest.display()));
    if stale_bmap.exists() {
        fs::remove_file(stale_bmap)?;
    }
    progress("Compressing image…".into());
    run_logged(
        Command::new("xz")
            .args(["-T2", "-3", "-k", "-f"])
            .arg(&dest),
        &mut log,
    )?;
    let compressed = PathBuf::from(format!("{}.xz", dest.display()));
    fs::remove_file(&dest)?;
    writeln!(log, "\nBUILD COMPLETE: {}", compressed.display())?;
    progress(format!("Image ready: {}", compressed.display()));
    Ok(compressed)
}

fn cloud_file(path: &str, body: &[u8], mode: &str) -> String {
    format!("  - path: {path}\n    owner: root:root\n    permissions: '{mode}'\n    encoding: b64\n    content: {}\n", b64_encode(body))
}

fn cloud_user_data(config: &str, agent: &[u8], _settings: &Config) -> String {
    let service = b"[Unit]\nDescription=Bootstrap robot companion computer\nConditionPathExists=!/var/lib/robot-provision/bootstrap-complete\nStartLimitIntervalSec=0\n\n[Service]\nType=oneshot\nExecStart=/usr/local/sbin/robot-provisioner\nStandardOutput=append:/var/log/robot-provision.log\nStandardError=append:/var/log/robot-provision.log\nRemainAfterExit=yes\nRestart=on-failure\nRestartSec=30s\nTimeoutStartSec=infinity\n\n[Install]\nWantedBy=multi-user.target\n";
    let packages_service = b"[Unit]\nDescription=Install and configure robot packages\nRequires=robot-provision.service\nWants=network-online.target\nAfter=robot-provision.service network-online.target\nConditionPathExists=/var/lib/robot-provision/bootstrap-complete\nConditionPathExists=!/var/lib/robot-provision/packages-complete\nStartLimitIntervalSec=0\n\n[Service]\nType=oneshot\nExecStart=/usr/local/sbin/robot-provisioner --packages\nStandardOutput=append:/var/log/robot-provision.log\nStandardError=append:/var/log/robot-provision.log\nRemainAfterExit=yes\nRestart=on-failure\nRestartSec=5min\nTimeoutStartSec=infinity\n\n[Install]\nWantedBy=multi-user.target\n";
    let bootstrap_user = format!(
        "users:\n  - default\n  - name: {}\n    gecos: Robot operator\n    groups: [adm, sudo]\n    shell: /bin/bash\n    sudo: [\"ALL=(ALL) NOPASSWD:ALL\"]\n    lock_passwd: false\nchpasswd:\n  expire: false\n  users:\n    - name: {}\n      password: {}\n      type: text\n\n",
        yaml_quote(&_settings.user),
        yaml_quote(&_settings.user),
        yaml_quote(&_settings.robot_password),
    );
    let commands = "runcmd:\n  - [systemctl, daemon-reload]\n  - [systemctl, enable, robot-provision.service]\n  - [systemctl, start, robot-provision.service]\n";
    // Ensure cloud-init expands the root partition/filesystem to the SD card
    // before the provisioner starts installing packages. The provisioner also
    // attempts growpart itself as a fallback.
    let growpart = "growpart:\n  mode: auto\n  devices: ['/']\n";
    format!(
        "#cloud-config\nkeyboard:\n  layout: gb\n  model: pc105\n{}{}write_files:\n{}{}{}{}\n{}",
        growpart,
        bootstrap_user,
        cloud_file("/etc/robot-provision/config.env", config.as_bytes(), "0600"),
        cloud_file("/usr/local/sbin/robot-provisioner", agent, "0755"),
        cloud_file(
            "/etc/systemd/system/robot-provision.service",
            service,
            "0644"
        ),
        cloud_file(
            "/etc/systemd/system/robot-packages.service",
            packages_service,
            "0644"
        ),
        commands
    )
}

fn cloud_network_config(wifi: &[Wifi]) -> String {
    // A missing or slow WiFi connection must not hold cloud-init's final
    // stage (which launches the first-boot provisioner) behind network-online.
    let mut out = String::from(
        "version: 2\nwifis:\n  wlan0:\n    dhcp4: true\n    optional: true\n    access-points:\n",
    );
    for network in wifi {
        out.push_str(&format!(
            "      {}:\n        password: {}\n",
            yaml_quote(&network.ssid),
            yaml_quote(&network.password)
        ));
    }
    out
}

fn yaml_quote(v: &str) -> String {
    format!(
        "\"{}\"",
        v.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

fn main() -> io::Result<()> {
    let mut args = std::env::args();
    let _program = args.next();
    let command = args.next();
    if command.as_deref() == Some("list") {
        let configs = stored_configs()?;
        if configs.is_empty() {
            println!("No saved image configs.");
        } else {
            for name in configs {
                println!("{name}");
            }
        }
        Ok(())
    } else if command.as_deref() == Some("build") {
        let name = args.next().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Usage: robot-image-tui build <saved-config-name>",
            )
        })?;
        let config = load_named_config(&name)?;
        validate(&config)?;
        build_image(&config, &name, |line| eprintln!("{line}"))?;
        Ok(())
    } else {
        run_tui(load_config()?)
    }
}
