Bundled fonts, all SIL OFL 1.1 (see LICENSE-*.txt).
Inter 4.1 (static TTF): interface text. Weights Regular, Medium, SemiBold, Bold.
Literata 3.103 (static TTF, default optical size): book titles and reading. Regular, Italic, SemiBold, Bold.
Sources and sha256 pins are in fetch.sh.
Run fetch.sh to refetch.
Reader families (Regular, Bold, Italic, BoldItalic where they exist), also OFL 1.1:
Bitter 2.x static (Regular, Bold, Italic; the 3.x release is variable-only), Noto Serif (hinted static, noto-fonts), Atkinson Hyperlegible (google/fonts).
Inter, Literata, Bitter, Noto Serif and Atkinson Hyperlegible are embedded in the rosie binary; user fonts come from the books folder, fonts/.
JetBrains Mono NL 2.304 (static TTF, no ligatures): the monospace family (`Family::Mono`), Regular and Bold; OFL 1.1, LICENSE-JetBrainsMono.txt. Embedded in the rosie binary.
