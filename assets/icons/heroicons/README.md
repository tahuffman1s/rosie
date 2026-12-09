# Heroicons (vendored)

- Project: Heroicons by Tailwind Labs, https://heroicons.com
- Tag: v2.2.0
- Source: https://github.com/tailwindlabs/heroicons/archive/refs/tags/v2.2.0.tar.gz
- sha256 of the tarball: 42bd31001127631a20270e7bd87ac13647bfcd628dd533e2ff31497068b4f7af
- License: MIT (see LICENSE)

`outline/` is `optimized/24/outline` and `solid/` is `optimized/24/solid` from the tarball,
every file, unmodified (324 + 324 SVGs). They are converted to Rust at build time by
crates/rosie-ui/build.rs; see docs/icons.md. Rosie's own icons in the same style are in
../eros/.
