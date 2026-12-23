#!/usr/bin/env bash
# Local/CI verification entry point.
# Regenerates the notice material and fails if generation changes the current files,
# or if any compliance check fails.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

# Installs the pinned tool versions (scripts/tool-versions.env) when missing.
# shellcheck source=../lib/tools.sh
source "$REPO_ROOT/scripts/lib/tools.sh"

fail() {
    echo "LICENSE-E2xx $*" >&2
    exit 1
}

# 1. cargo-deny policy check (licenses, sources, bans, advisories).
command -v cargo >/dev/null 2>&1 || fail "cargo not found on PATH"
ensure_cargo_tool cargo-deny "$CARGO_DENY_VERSION" || fail "cannot install cargo-deny $CARGO_DENY_VERSION"

# Allows skipping advisories offline or in pre-commit hooks: advisories depend on
# fetching the advisory database rather than only the committed tree.
deny_checks=(licenses sources bans advisories)
if [[ "${LICENSE_CHECK_SKIP_ADVISORIES:-0}" == 1 ]]; then
    deny_checks=(licenses sources bans)
fi
cargo deny --manifest-path "$REPO_ROOT/Cargo.toml" check "${deny_checks[@]}"

# 2. Snapshot and regenerate notices, then fail if generation changed them.
check_tmp_dir="$(mktemp -d)"
trap 'rm -rf "$check_tmp_dir"' EXIT
generated_files=("THIRD-PARTY-NOTICES.md" "scripts/licenses/about.toml")
for rel in "${generated_files[@]}"; do
    mkdir -p "$check_tmp_dir/$(dirname "$rel")"
    cp "$REPO_ROOT/$rel" "$check_tmp_dir/$rel"
done

"$REPO_ROOT/scripts/licenses/generate.sh"

generated_material_changed=false
for rel in "${generated_files[@]}"; do
    if ! cmp --silent "$check_tmp_dir/$rel" "$REPO_ROOT/$rel"; then
        generated_material_changed=true
    fi
done

if [[ "$generated_material_changed" == true ]]; then
    echo "LICENSE-E201 generated license material is stale: run scripts/licenses/generate.sh" >&2
    for rel in "${generated_files[@]}"; do
        diff --unified \
            --label "$rel.before" \
            --label "$rel.after" \
            "$check_tmp_dir/$rel" \
            "$REPO_ROOT/$rel" >&2 || true
    done
    exit 1
fi

echo "license-compliance: OK"
