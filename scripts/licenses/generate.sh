#!/usr/bin/env bash
# Deterministic regeneration entry point for license notice material.
# Produces THIRD-PARTY-NOTICES.md.
# Do not edit the generated file by hand; run this script instead.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

SCRIPTS_DIR="$REPO_ROOT/scripts/licenses"

# Installs the pinned tool versions (scripts/tool-versions.env) when missing.
# shellcheck source=../lib/tools.sh
source "$REPO_ROOT/scripts/lib/tools.sh"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

fail() {
    echo "LICENSE-E201 $*" >&2
    exit 1
}

command -v cargo >/dev/null 2>&1 || fail "cargo not found on PATH"

# 1. Use the pinned tool version. cargo-about only builds its binary with the cli feature.
ensure_cargo_tool cargo-about "$CARGO_ABOUT_VERSION" --features cli \
    || fail "cannot install cargo-about $CARGO_ABOUT_VERSION"

# 2. Sync the cargo-about accepted-license list from deny.toml (single source).
python3 "$SCRIPTS_DIR/sync_allowlist.py"

# 3. Validate the asset manifest and render the non-Cargo asset sections.
python3 "$SCRIPTS_DIR/check_assets.py" --emit "$TMP_DIR/assets.md"

# 4. Render the Rust dependency sections.
cargo about generate --manifest-path "$REPO_ROOT/Cargo.toml" \
    --config "$SCRIPTS_DIR/about.toml" \
    --format handlebars \
    --fail \
    --locked \
    --output-file "$TMP_DIR/rust.md" \
    "$SCRIPTS_DIR/about.hbs"

# 5. Combine into the final document and normalize CRLF line endings
# from upstream license texts so every generator path produces the same bytes.
{
    cat "$SCRIPTS_DIR/notices-intro.md"
    printf '\n'
    cat "$TMP_DIR/assets.md"
    printf '\n'
    cat "$TMP_DIR/rust.md"
} | tr -d '\r' > "$REPO_ROOT/THIRD-PARTY-NOTICES.md"

echo "wrote THIRD-PARTY-NOTICES.md"
