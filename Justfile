set shell := ["bash", "-cu"]

tui_manifest := "tools/file-based-provisioner/Cargo.toml"
tui_target := "tools/file-based-provisioner/target/release/robot-image-tui"

default: build

# Build the Rust TUI and place a runnable copy in the repository root.
build:
    cargo build --release --manifest-path {{tui_manifest}}
    cp {{tui_target}} ./robot-image-tui

# Run the Rust TUI from the repository root.
tui:
    ./robot-image-tui

# Build from a saved encrypted config (for example: just image ugv-ardurover).
image config:
    ./robot-image-tui build {{config}}

# List the names of saved encrypted image configs.
image-list:
    ./robot-image-tui list
