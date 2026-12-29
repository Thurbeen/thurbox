#!/usr/bin/env bash
set -euo pipefail

version="${1:-v2.0.3}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
out="$root/crates/fleet-api/src/secret_text/shapes.rs"
source_url="https://raw.githubusercontent.com/betterleaks/betterleaks/$version"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

curl -fsSL "$source_url/config/betterleaks.toml" -o "$work/betterleaks.toml"
curl -fsSL "$source_url/LICENSE" -o "$work/LICENSE"
python3 -I "$root/scripts/fleet/secret_shapes.py" "$version" "$work/betterleaks.toml" "$work/LICENSE" >"$work/shapes.rs"
cp "$work/shapes.rs" "$out"
echo "wrote $out from Betterleaks $version"
