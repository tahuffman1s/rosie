# Rosie

**R**ust **O**pen **S**ource **I**nteractive **E**-reader: the interface of
[eros](https://github.com/tahuffman1s), its owner's own system for the PocketBook
InkPad Lite (PB970). One static Rust program, made for e-ink: a library built around
covers, a reader on MuPDF, first-class Calibre support, and updates for itself and the
system.

What it is drawn with and what apps are made with is the [Rosie SDK](https://github.com/tahuffman1s/rosie-sdk)
(widgets, display, fonts and icons, the app format, updates); the apps are in the
[store](https://github.com/tahuffman1s/rosie-apps).

Early work in progress. See [docs/DESIGN.md](docs/DESIGN.md).

    cargo test                                            # on the computer
    cargo run -p rosie -- --sim out/                      # screens as PNG
    cargo build --release --target armv7-unknown-linux-musleabihf   # the device

A change to the SDK is pushed there; `sdk.yml` here takes it within the hour if Rosie's tests pass
with it. To try one before that, with the SDK's checkout beside this one, in `Cargo.toml` (not to be
committed):

```toml
[patch."https://github.com/tahuffman1s/rosie-sdk"]
rosie-app = { path = "../rosie-sdk/crates/rosie-app" }
rosie-markdown = { path = "../rosie-sdk/crates/rosie-markdown" }
rosie-dict = { path = "../rosie-sdk/crates/rosie-dict" }
rosie-platform = { path = "../rosie-sdk/crates/rosie-platform" }
rosie-ui = { path = "../rosie-sdk/crates/rosie-ui" }
rosie-update = { path = "../rosie-sdk/crates/rosie-update" }
```

Copyright (C) 2026 Travis Huffman and the Rosie contributors. Licensed under AGPL-3.0-or-later; see [LICENSE](LICENSE).

License: AGPL-3.0-or-later (Rosie embeds MuPDF). Vendored third-party files: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Icons: [docs/icons.md](https://github.com/tahuffman1s/rosie-sdk/blob/main/docs/icons.md) of the SDK.
