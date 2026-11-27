# File Based Provisioner

Ubuntu Server image factory for headless robot provisioning.

The first target is the official Ubuntu 24.04.5 LTS Raspberry Pi Server image,
with ROS 2 Jazzy for the TurtleBot3 profiles. Ubuntu publishes the Pi cloud-init
seed on its FAT boot partition; the factory replaces that seed with WiFi,
robot settings, and a cross-compiled Rust provisioner. That seed configures
headless first boot. Cloud-init creates the configured robot account before
starting provisioning, so its login is available even when the network is
down. Bootstrap sets the hostname and account, then queues a separate package
service. That service applies netplan, grows the root filesystem to the SD card
when needed, waits for DNS, brings up SSH, refreshes apt metadata, and joins
Tailscale before any large package install. Pixi is installed system-wide
during package provisioning, after the base packages and Tailscale are
established.

Profiles: TurtleBot3 Burger, TurtleBot3 Waffle, UAV (ArduPilot), and UGV
(ArduRover). The TUI lets you select Raspberry Pi 4 or Pi 5. Pi 4 and Pi 5 use
the same generic arm64 Ubuntu image; the selection is retained in the output
name and provisioning settings. The presets follow the current profiles:
TurtleBot3 defaults to Pi 4, while UAV and UGV default to Pi 5. Any profile can
be switched to either board in the TUI.

## Host requirements

- Linux host with `just`, Rust/Cargo, `aarch64-unknown-linux-gnu` Rust target,
  either `aarch64-linux-gnu-gcc` or Zig, `curl`, `sha256sum`, `xz`, `sfdisk`,
  `mtools`, and `age`
- Internet access to retrieve the official Ubuntu image/checksum and Ubuntu and
  Tailscale packages during robot provisioning

Install the `age` command on the build host before saving or loading the
encrypted configuration. The TUI reports a specific missing-`age` error if the
command is unavailable.

## Start

```sh
just build
./robot-image-tui
```

The Rust TUI keeps named encrypted configs in
`configs/private/robot-configs/<name>.age`. Press `s` to save the current setup
under a name and `l` to open the stored-config list and load one. The store and
local plaintext configs are ignored by Git. Configs are encrypted to the host's
`~/.ssh/id_ed25519.pub` (or `id_rsa.pub`) and decrypted with its matching
private key. Set `ROBOT_IMAGE_SSH_KEY` to use a different private key path.
If no key exists, create one with `ssh-keygen -t ed25519`; there is no
application-generated passphrase. A passphrase-protected SSH key may still ask
for its own passphrase when it is used. Keep the private key backed up: without
it the encrypted configs cannot be recovered.

In the TUI, select **Robot login password** and press Enter to set the password
for the configured robot account. The field is masked. The provisioner sets
that password, enables SSH password authentication, then clears it from the
on-robot provisioning config. Use `ssh <robot-user>@<robot-hostname>` with the
configured username and password to log in over the network.

Configs previously saved with age's generated passphrase cannot be decrypted
by this SSH-key method. Save those settings again as a new named config.

The `Build image` action downloads the pinned Ubuntu LTS image, validates its
SHA256 using the official `SHA256SUMS`, customizes a copy, and writes the
result to `output/`. The base image is never modified.

## Tailscale

The reusable auth key is supplied in the encrypted config. On first boot, the
provisioner sets the hostname from the configured prefix and the WiFi MAC
suffix, brings up SSH, refreshes apt metadata, installs/enables `tailscaled`,
then authenticates using that hostname before installing the larger package
groups
or building the robot stack. The key is stored root-only in the running system
and deleted after successful authentication; a failed enrollment leaves the
key in place for the next retry. The flashable image contains credentials and
must be handled as a secret; the output file is created with owner-only
permissions. The first-boot service removes the cloud-init seed from the
running Pi only after all provisioning steps succeed.

## Current scope

The first-boot Rust provisioner configures WiFi, MAC-derived hostnames and the
configured robot account password before scheduling packages. The package
service configures SSH next, refreshes apt metadata, joins Tailscale, then
installs common Ubuntu packages, installs the selected robot stack, and
finally installs optional developer/Python/research groups. It clears the
password from the on-robot provisioning config after setting it.

Bootstrap and package output are written to `/var/log/robot-provision.log`.
Each step records a marker in `/var/lib/robot-provision/steps/` when it
succeeds; failed or dependency-blocked steps are listed in
`/var/lib/robot-provision/bootstrap-pending-steps` or
`/var/lib/robot-provision/packages-pending-steps`. The services retry pending
steps after a delay and skip completed steps. Inspect retry state with
`systemctl status robot-packages.service`.
TurtleBot3 profiles install ROS 2 Jazzy,
build the TurtleBot3 and sensor-driver workspace, configure model/domain/LDS
settings, flash the matching OpenCR firmware, and enable bringup. UAV and UGV
profiles share the MAVLink Router stack and UART setup; their hostname prefixes
and model names distinguish ArduPilot from ArduRover. Waffle maps to the
`waffle_pi` ROS/OpenCR model; Burger maps to `burger`. Both use ROS domain 30
and LDS-02 by default. The default MAVLink
route reads `/dev/serial0` at 921600 baud and offers a UDP server on port 14550;
the TUI lets you change those three settings. Camera support and
developer/Python/research package groups can be changed per saved config.

## Python projects with Pixi

Pixi is available at `/usr/local/bin/pixi` after image provisioning. For a
one-off run of a script that needs `pymavlink`, use:

```sh
cd ~/jsumo
pixi exec --with pymavlink python3 test_uart_mavlink.py
```

Pixi creates and caches an isolated environment for the command, avoiding
Ubuntu's restriction on installing packages into the system Python. For a
repeatable project environment, use `pixi init`, `pixi add --pypi pymavlink`,
then run the script with `pixi run python test_uart_mavlink.py`.

The Tailscale reusable auth key remains in the encrypted host config and is
embedded in the image for first boot. The provisioner sets the MAC-derived
hostname before joining, uses the key via a root-only file, and removes the key
and cloud-init seed after successful enrollment. Treat each output image as a
secret; it is created with owner-only file permissions.
