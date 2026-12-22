#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")" && pwd)"

cat <<'BANNER'
  _____  _              _     __  __
 |  ___|| |  __ _  ___ | |__ |  \/  |  __ _  _ __
 | |_   | | / _` |/ __|| '_ \| |\/| | / _` || '_ \
 |  _|  | || (_| |\__ \| | | | |  | || (_| || |_) |
 |_|    |_| \__,_||___/|_| |_|_|  |_|\__,_|| .__/
                                           |_|
BANNER
printf '\n'

fail() {
  printf 'FlashMap installer: %s\n' "$1" >&2
  exit 1
}

if [[ ! -f "$root/Cargo.toml" || ! -f "$root/crates/flashmap-cli/Cargo.toml" ]]; then
  command -v curl >/dev/null 2>&1 || fail "curl is required to download FlashMap from GitHub."
  command -v tar >/dev/null 2>&1 || fail "tar is required to unpack the FlashMap source archive."
  source_tmp="$(mktemp -d "${TMPDIR:-/tmp}/flashmap-install.XXXXXX")"
  trap 'rm -rf "$source_tmp"' EXIT
  archive_url="https://codeload.github.com/TvogInc/FlashMap/tar.gz/refs/heads/main"
  printf 'Downloading FlashMap source from %s...\n' "$archive_url"
  curl --fail --location --silent --show-error "$archive_url" -o "$source_tmp/flashmap.tar.gz" \
    || fail "Could not download TvogInc/FlashMap from GitHub. Check the repository URL and network connection."
  mkdir "$source_tmp/source"
  tar -xzf "$source_tmp/flashmap.tar.gz" --strip-components=1 -C "$source_tmp/source" \
    || fail "The downloaded FlashMap source archive could not be unpacked."
  [[ -f "$source_tmp/source/Cargo.toml" ]] \
    || fail "The downloaded GitHub archive does not contain the FlashMap project."
  bash "$source_tmp/source/install.sh" "$@"
  exit $?
fi

confirm_install() {
  local answer
  printf '%s [Y/N]: ' "$1"
  if ! IFS= read -r answer; then
    printf '\n'
    return 1
  fi
  [[ "$answer" =~ ^([Yy]|[Yy][Ee][Ss])$ ]]
}

ensure_rust() {
  command -v cargo >/dev/null 2>&1 && return
  confirm_install "Rust/Cargo is missing. Install the stable Rust toolchain with rustup?" \
    || fail "Rust/Cargo is required. Install it from https://rustup.rs/ and rerun this installer."
  command -v curl >/dev/null 2>&1 || fail "curl is required to install Rust automatically; install Rust from https://rustup.rs/."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  if [[ -f "$HOME/.cargo/env" ]]; then
    # rustup updates future shells; load Cargo into this installer process too.
    . "$HOME/.cargo/env"
  fi
  command -v cargo >/dev/null 2>&1 || fail "Rust installation did not make Cargo available. Open a new terminal and rerun this installer."
}

ensure_linux_dependencies() {
  if command -v pkg-config >/dev/null 2>&1 \
    && pkg-config --exists gtk+-3.0 appindicator3-0.1 x11 xkbcommon \
    && command -v curl >/dev/null 2>&1; then
    return
  fi

  confirm_install "Linux build libraries (GTK, AppIndicator, X11, xkbcommon) or curl are missing. Install them with apt?" \
    || fail "Install pkg-config, GTK 3, AppIndicator, X11, xkbcommon, and curl, then rerun this installer."
  command -v apt-get >/dev/null 2>&1 \
    || fail "Automatic Linux prerequisite installation supports apt-based distributions. Install the build libraries manually and rerun."
  command -v sudo >/dev/null 2>&1 || fail "sudo is required to install Linux system libraries."
  sudo apt-get update
  sudo apt-get install -y ca-certificates curl pkg-config libgtk-3-dev libappindicator3-dev libx11-dev libxkbcommon-dev

  command -v pkg-config >/dev/null 2>&1 \
    && pkg-config --exists gtk+-3.0 appindicator3-0.1 x11 xkbcommon \
    || fail "Linux build libraries are still unavailable after installation."
}

case "$(uname -s)" in
  Darwin)
    ensure_rust
    if ! command -v swift >/dev/null 2>&1 \
      || ! command -v xcode-select >/dev/null 2>&1 \
      || ! xcode-select -p >/dev/null 2>&1; then
      confirm_install "Swift/Xcode Command Line Tools are missing. Open the macOS installer now?" \
        || fail "Xcode Command Line Tools are required to build the macOS app."
      command -v xcode-select >/dev/null 2>&1 \
        || fail "Install Xcode Command Line Tools manually, then rerun this installer."
      xcode-select --install
      fail "Finish the Xcode Command Line Tools installation, then rerun ./install.sh."
    fi
    (cd "$root/macos/FlashMapHUD" && swift build -c release)
    cargo build --manifest-path "$root/Cargo.toml" --release -p flashmap-cli
    FLASHMAP_MACOS_APP_BINARY="$root/macos/FlashMapHUD/.build/release/FlashMap" \
      "$root/target/release/flashmap" install --app
    ;;
  Linux)
    ensure_linux_dependencies
    ensure_rust
    cargo build --manifest-path "$root/Cargo.toml" --release -p flashmap-cli --features desktop
    "$root/target/release/flashmap" install --app
    ;;
  *)
    echo "Unsupported operating system. On Windows, run install.ps1 from PowerShell." >&2
    exit 1
    ;;
esac
