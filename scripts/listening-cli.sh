#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors
#
# scripts/listening-cli.sh: for the Listening pack workflow. Clones
# OxiGuitar into .oxiguitar at the tag this plugin's SDK comes from (its
# reference songs are the ones played), builds its command line there, and
# puts the newest released Guitar Pro plugins in the folder the program
# looks in (target/lib/oxiguitar/plugins), each as NAME.oxp. The MIDI
# plugin under test is this repository's own, copied in afterwards. This
# is CI fetching test material; OxiGuitar itself downloads nothing.
set -euo pipefail
tag=$(sed -n 's/^oxiguitar-plugin = {.* tag = "\(v[^"]*\)".*/\1/p' Cargo.toml)
[[ -n "$tag" ]] || { echo "listening-cli.sh: no SDK tag in Cargo.toml" >&2; exit 2; }
git clone --depth 1 --branch "$tag" https://github.com/mateusrdp/oxiguitar .oxiguitar
cd .oxiguitar
cargo build --release --locked -p oxiguitar-cli
plugins=target/lib/oxiguitar/plugins
mkdir -p "$plugins"
files=$(scripts/released-plugins.sh "$RUNNER_TEMP/guitarpro" guitarpro)
for f in "$files"/*-linux-x86_64.oxp; do
  name=$(basename "$f")
  cp "$f" "$plugins/${name%%-*}.oxp"
done
