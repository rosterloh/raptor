#!/usr/bin/env bash
# Stop hook: lint before Claude finishes if Rust code differs from main.
# Exit 2 sends the failure back to Claude; any other exit lets it finish.
set -uo pipefail
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0

# Second stop after a block: let it finish rather than loop on the same error.
grep -q '"stop_hook_active": *true' && exit 0

base=$(git merge-base HEAD origin/main 2>/dev/null || echo HEAD)
git diff --quiet "$base" -- '*.rs' '*Cargo.toml' Cargo.lock 2>/dev/null &&
  [ -z "$(git ls-files --others --exclude-standard -- '*.rs')" ] && exit 0

if command -v mise >/dev/null; then
  out=$(mise run lint 2>&1)
else
  out=$(cargo fmt --all --check 2>&1 && cargo clippy --workspace --all-targets -- -D warnings 2>&1)
fi || { printf 'Lint failed; fix before finishing:\n%s\n' "$(tail -n 60 <<<"$out")" >&2; exit 2; }
