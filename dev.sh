#!/bin/sh
# Runs a command in the dev container (docker build -t tiamat-dev -f docker/dev.Dockerfile .)
# with cached crates and build output:
#   ./dev.sh cargo test
#   ./dev.sh cargo clippy --all-targets -- -D warnings
# Git Bash would rewrite /src into a Windows path.
export MSYS_NO_PATHCONV=1
exec docker run --rm -i \
  -v "$(pwd -W 2>/dev/null || pwd)":/src \
  -v tiamat-cargo-registry:/usr/local/cargo/registry -v tiamat-cargo-target:/src/target \
  -w /src ${DEV_DOCKER_ARGS} tiamat-dev "$@"
