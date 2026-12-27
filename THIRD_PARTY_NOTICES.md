# Third-party notices

Rosie is AGPL-3.0-or-later (see LICENSE). Everything it builds on keeps its own licence. This
file records what is vendored in the tree and what is compiled into the `rosie` binary from
outside it. The complete, generated texts (every Rust crate's licence and NOTICE files, the C
libraries' licences, the font licences) ship in the eros system image in
`/usr/share/licenses/rosie/` and `/usr/share/licenses/<component>/`; the generator is
`tools/release/notices/gen.py` in the eros repository, which fails when a dependency has no
licence text.

## Rust crates

Every Cargo dependency of the `rosie` binary (normal and build dependencies for
armv7-unknown-linux-musleabihf; `cargo metadata` lists them) is under a permissive licence:
MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, 0BSD, Unlicense, CC0-1.0, MIT-0,
Unicode-3.0 or CDLA-Permissive-2.0 (or an OR of them). Where a crate offers a choice,
MIT is used, Apache-2.0 for `self_cell` (offered as Apache-2.0 OR GPL-2.0-only). The index of
packages, versions and the licence used for each is `rust-crates.txt`, the texts are in
`rust-crates-licenses.txt`, both in `/usr/share/licenses/rosie/`.

One is not: Tusche (https://github.com/tahuffman1s/tusche), the dot renderer that the SDK's
game screen takes its tiles from, is AGPL-3.0-or-later like Rosie, by the same author.

The Rust standard library, `core`, `alloc` and `compiler_builtins` (MIT OR Apache-2.0) are
linked statically into the binary.

## Heroicons v2.2.0

MIT License, Copyright (c) Tailwind Labs, Inc. https://github.com/tailwindlabs/heroicons

The unmodified 24 px outline and solid SVGs are in the Rosie SDK
(https://github.com/tahuffman1s/rosie-sdk), assets/icons/heroicons/ (the full licence
text is assets/icons/heroicons/LICENSE there; tag and checksum in its README.md). They are
converted to Rust constants at build time and drawn as the interface icons.

## Fonts (SIL Open Font License 1.1)

Embedded in the binary; the licence file of each family is in assets/fonts/ of the SDK (LICENSE-*.txt)
and in `/usr/share/licenses/rosie/fonts/`:

- Inter 4.1 (Copyright (c) 2016 The Inter Project Authors), LICENSE-Inter.txt
- Literata 3.103 (Copyright 2017 The Literata Project Authors), LICENSE-Literata.txt
- Bitter 2.x (Copyright (c) 2011 Sol Matas), LICENSE-Bitter.txt
- Noto Serif (Copyright 2018 The Noto Project Authors), LICENSE-NotoSerif.txt
- Atkinson Hyperlegible (Copyright Braille Institute of America, Inc., 2020), LICENSE-Atkinson.txt
- JetBrains Mono NL 2.304 (Copyright 2020 The JetBrains Mono Project Authors), LICENSE-JetBrainsMono.txt

## MuPDF 1.26.7

AGPL-3.0-or-later, Copyright Artifex Software, Inc. https://mupdf.com. Built from the pinned
source tarball (crates/rosie-reader/build.rs) and linked statically. The fonts MuPDF embeds
are the URW++ Nimbus base fonts ((C) 2014 URW++ Design & Development, distributed with MuPDF
under its AGPL-3.0-or-later terms); the CJK, Noto, symbol, emoji, historic and SIL font packs are
not compiled in. Not compiled in either: MuJS, extract, brotli, XPS, SVG, Tesseract, curl.

MuPDF bundles the libraries below; the ones listed are those compiled into Rosie.

- FreeType 2.13.3, under the FreeType Licence (FTL; the alternative GPL-2.0-or-later is not used):
  *Portions of this software are copyright (c) 2024 The FreeType Project (www.freetype.org).
  All rights reserved.*
- IJG libjpeg 9f: *This software is based in part on the work of the Independent JPEG Group.*
  Copyright (C) 1991-2024, Thomas G. Lane, Guido Vollbeding.
- Little CMS (lcms2mt, Artifex's thread-safe lcms2 2.16), MIT, Copyright (c) 2023 Marti Maria Saguer.
- OpenJPEG 2.5.3, BSD-2-Clause, Copyright the OpenJPEG contributors (see its LICENSE).
- HarfBuzz 6.0.0, "Old MIT", Copyright Google, Inc. and the other holders named in its COPYING.
- Gumbo HTML5 parser 0.10.1, Apache-2.0, Copyright Google Inc.
- jbig2dec 0.20, AGPL-3.0-or-later, Copyright Artifex Software, Inc.
- zlib 1.3.1, Zlib licence, Copyright (C) 1995-2022 Jean-loup Gailly and Mark Adler.
- Adobe CMap resources 10.005, BSD-3-Clause, Copyright 1990-2015 Adobe Systems Incorporated.

## libarchive 3.8.1

BSD-2-Clause, Copyright (c) 2003-2018 Tim Kientzle and others (see its COPYING). Built read-only
for RAR4/RAR5 (CBR files), without zlib, bzip2, lzma, zstd, lz4, crypto or XML support.

## djvulibre 3.5.28

GPL-2.0-or-later, Copyright (c) 2002 Leon Bottou and Yann Le Cun, (c) 2001 AT&T. libdjvu is built
from the pinned tarball (crates/rosie-djvu/build.rs) and linked statically. DjVuLibre is derived
from the DjVu Reference Library of LizardTech, Inc.; the notice LizardTech authorised
(Copyright (c) 1999-2001 LizardTech, Inc. All Rights Reserved) is in the COPYRIGHT file of the
djvulibre sources and in `/usr/share/licenses/djvulibre/`.

## SQLite

Public domain. The amalgamation bundled by the `libsqlite3-sys` crate (3.54.1 with the lockfile
used for this release) is compiled in; its author's notice is a blessing, reproduced in
`/usr/share/licenses/sqlite/`.

## Hyphenation patterns

English (US) Liang/TeX patterns, hyph-en-us.pat.txt of https://github.com/hyphenation/tex-hyphen
(commit 5684c0f), embedded as crates/rosie-reader/csrc/hyph_en.h. Copyright (C) 1990, 2004, 2005
Gerard D.C. Kuiken. Copying and distribution of the file, with or without modification, are
permitted in any medium without royalty provided the copyright notice and this notice are
preserved.

## KindleUnpack (code derived from it)

crates/rosie-reader/src/kf8.rs translates parts of KindleUnpack
(https://github.com/kevinhendricks/KindleUnpack) into Rust: the PalmDOC decompressor, the
INDX/TAGX tag-map reader and the skeleton/fragment reassembly. KindleUnpack: based on the initial
mobipocket version, Copyright (C) 2009 Charles M. Hannum; extensions and improvements Copyright
(C) 2009-2014 P. Durrant, K. Hendricks, S. Siebert, fandrieu, DiapDealer, nickredding, tkeo.
Licensed under the GNU General Public License version 3; combined into this AGPL-3.0 work under
section 13 of both licences (the GPL-3.0 text is at https://www.gnu.org/licenses/gpl-3.0.txt).

## libstdc++, libgcc and musl libc

The binary is static. libstdc++ and libgcc (GCC 15.3.0, Bootlin toolchain) are GPL-3.0-or-later
with the GCC Runtime Library Exception, which allows the combination under Rosie's licence.
musl 1.2.6 is MIT, Copyright (c) 2005-2020 Rich Felker, et al. Texts are in
`/usr/share/licenses/libstdc++/` and `/usr/share/licenses/musl/`.
