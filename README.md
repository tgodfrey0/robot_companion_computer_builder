# Robot Image Builder

Rust based image factory and first boot provisioner for robot companion
computers. It builds unattended Ubuntu 24.04.5 Server images for Raspberry Pi
4 and 5, with ROS 2 Jazzy profiles for TurtleBot3 Burger and Waffle, UAV
(ArduPilot), and UGV (ArduRover).

## Build and configure

Host requirements: `just`, Rust/Cargo with the `aarch64-unknown-linux-gnu`
target, either `aarch64-linux-gnu-gcc` or Zig, `age`, `ssh-keygen`, `curl`,
`sha256sum`, `xz`, `bmaptool`, `sfdisk`, and `mtools`.

```sh
just build
just tui
```

Use the full-screen TUI to select a profile and Pi model, set WiFi and the
reusable Tailscale auth key, set the robot login password, and configure
packages and robot features. Press `s` to save a named config and `l` to load
one. Encrypted configs live in
`configs/private/robot-configs/` and use the host's `~/.ssh/id_ed25519` (or
`id_rsa`) key pair. Set `ROBOT_IMAGE_SSH_KEY` to choose another private key.
Keep that private key backed up; the encrypted configs cannot be recovered
without it.

## Build an image

Press `b` in the TUI to build using the current settings. Or build a saved
config directly:

```sh
just image ugv-ardurover
```

Each image is written under `output/<config-name>/` as a compressed `.img.xz`
with a per-image build log alongside it. The
builder verifies Ubuntu's published SHA256SUMS (using its local cached copy if
the checksum host is temporarily unreachable), injects cloud-init network and
provisioning files into the image, and cross-compiles a Rust first boot
provisioner for ARM64.

Flash the compressed image with a full write:

```sh
sudo bmaptool copy --nobmap \
  output/ugv-ardurover/robot-ubuntu-24.04.5-pi5-ugv.img.xz /dev/sdX
```

Replace `/dev/sdX` with the robot's SD card device. `bmaptool` decompresses the
image while copying. The full write ensures zero-filled filesystem sectors
replace stale data on reused media.

On first boot the robot joins WiFi, derives its hostname from the WLAN MAC
address, brings up SSH, refreshes apt metadata, then joins Tailscale before
installing packages or the selected robot stack. The configured robot account
accepts SSH password login and has passwordless `sudo`.

Provisioning is split into small steps with completion markers under
`/var/lib/robot-provision/steps/`. A failed step is recorded in
`bootstrap-pending-steps` or `packages-pending-steps`; systemd retries pending
steps after a delay while skipping steps that already succeeded. The log
includes `df -h /` and `lsblk` output to help diagnose disk-full failures.
