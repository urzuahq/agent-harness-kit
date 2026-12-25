#!/usr/bin/env bash
# Shows that the ban on urzua's crates can fail: plants one as a dependency in a
# copy of the workspace and expects cargo-deny to name it.
set -euo pipefail

copy=$(mktemp -d)
trap 'rm -rf "$copy"' EXIT
git ls-files -z -- Cargo.toml Cargo.lock deny.toml rust-toolchain.toml crates | xargs -0 cp --parents -t "$copy"
cd "$copy"
mkdir -p planted/src
touch planted/src/lib.rs
printf '[package]\nname = "urzua-core"\nversion = "0.0.0"\nedition = "2021"\nlicense = "MIT"\npublish = false\n' > planted/Cargo.toml
sed -i 's/members = \["crates\/\*"\]/members = ["crates\/*", "planted"]/' Cargo.toml
sed -i 's/^\[dependencies\]$/&\nurzua-core = { path = "..\/..\/planted" }/' crates/agent-harness-kit/Cargo.toml

if out=$(cargo deny --color never check bans 2>&1); then
  echo "::error::cargo-deny passed with urzua-core planted" >&2
  exit 1
fi
grep -q "crate 'urzua-core = 0.0.0' is explicitly banned" <<< "$out" || {
  echo "::error::cargo-deny failed, but not on the planted crate:" >&2
  echo "$out" >&2
  exit 1
}
echo "the planted urzua-core is refused"
