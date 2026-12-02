#!/usr/bin/env bash
# Usage: check-addon.sh <godot binary> <addons dir>
# Copies the addon into a new, empty project and runs check.gd there with headless Godot.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
project="$(mktemp -d)"
cp -r "$2" "$project/addons"
printf 'config_version=5\n\n[application]\nconfig/name="check"\n' > "$project/project.godot"
cp "$here/check.gd" "$project/check.gd"
"$1" --headless --path "$project" --import || true
"$1" --headless --fixed-fps 60 --path "$project" -s res://check.gd
