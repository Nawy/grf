#!/bin/sh
# Installs the latest grf for the current user on a Mac, or updates it:
#   curl -fsSL https://github.com/Nawy/grf/releases/latest/download/install.sh | sh
# To uninstall, delete ~/.local/bin/grf.
set -eu

main() {
    source='https://github.com/Nawy/grf/releases/latest/download'
    folder="$HOME/.local/bin"

    if [ "$(uname -s)" != Darwin ]; then
        echo "This installs grf on macOS only. See https://github.com/Nawy/grf" >&2
        exit 1
    fi
    # Asks for the processor itself: `uname -m` is wrong in a terminal under Rosetta.
    if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
        name=grf-macos-arm64.tar.gz
    else
        name=grf-macos-x64.tar.gz
    fi

    temp=$(mktemp -d)
    trap 'rm -rf "$temp"' EXIT
    echo "Downloading $name"
    curl -fsSL "$source/$name" -o "$temp/$name"
    curl -fsSL "$source/SHA256SUMS" -o "$temp/SHA256SUMS"
    hash=$(shasum -a 256 "$temp/$name" | cut -d ' ' -f 1)
    if ! grep -qxF "$hash  $name" "$temp/SHA256SUMS"; then
        echo "The checksum of $name is wrong. Nothing was installed." >&2
        exit 1
    fi
    tar -xzf "$temp/$name" -C "$temp" grf
    mkdir -p "$folder"
    # Not written over a program that may be running.
    mv -f "$temp/grf" "$folder/grf"

    echo "Installed $("$folder/grf" --version) in $folder"
    case ":$PATH:" in
        *":$folder:"*) echo "Start it with: grf" ;;
        *)
            echo "Start it with: $folder/grf"
            echo "To start it with just grf, add this line to ~/.zprofile and open a new terminal:"
            echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
            ;;
    esac
}

# In a function, so that nothing runs if the download of this script breaks off.
main
