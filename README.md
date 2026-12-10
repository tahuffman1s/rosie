# Rosie

**R**ust **O**pen **S**ource **I**nteractive **E**-reader: the interface of
[eros](https://github.com/tahuffman1s), its owner's own system for the PocketBook
InkPad Lite (PB970). One static Rust program, made for e-ink: a library built around
covers, a reader on MuPDF, first-class Calibre support, and updates for itself and the
system.

Early work in progress. See [docs/DESIGN.md](docs/DESIGN.md).

    cargo test                                            # on the computer
    cargo run -p rosie -- --sim out/                      # screens as PNG
    cargo build --release --target armv7-unknown-linux-musleabihf   # the device

Copyright (C) 2026 Travis Huffman and the Rosie contributors. Licensed under AGPL-3.0-or-later; see [LICENSE](LICENSE).

License: AGPL-3.0-or-later (Rosie embeds MuPDF). Vendored third-party files: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Icons: [docs/icons.md](docs/icons.md).
