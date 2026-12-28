#!/bin/sh
# Installs the latest grf for the current user on a Mac, or updates it:
#   curl -fsSL https://github.com/Nawy/grf/releases/latest/download/install.sh | sh
# To uninstall, delete ~/.local/bin/grf. The line that this adds to your shell profile, if
# ~/.local/bin is not on your PATH yet, can stay or go.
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
        *) add_to_path ;;
    esac
}

# Terminals on a Mac read these files whenever they open a window.
add_to_path() {
    line='export PATH="$HOME/.local/bin:$PATH"'
    case "${SHELL:-}" in
        */zsh) profile="${ZDOTDIR:-$HOME}/.zprofile" ;;
        # A new .bash_profile would hide an existing .profile.
        */bash)
            profile="$HOME/.bash_profile"
            [ -e "$profile" ] || profile="$HOME/.profile"
            ;;
        *)
            echo "Add $folder to the PATH of your shell, then start it with: grf"
            return
            ;;
    esac
    if ! grep -qxF "$line" "$profile" 2>/dev/null; then
        # On a line of its own, even if the last one has no end.
        if ! printf '\n%s\n' "$line" >> "$profile"; then
            echo "Cannot write to $profile. Start it with: $folder/grf"
            return
        fi
        echo "Added $folder to your PATH in $profile"
    fi
    echo "Open a new terminal window and start it with: grf"
}

# In a function, so that nothing runs if the download of this script breaks off.
main
