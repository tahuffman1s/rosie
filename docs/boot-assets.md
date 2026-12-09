# Boot assets: boot logo and sleep image

Rosie's Settings pages (Boot logo, Sleep image) write two pictures that the boot stage
and Rosie itself show. This file is the format. The **boot stage (Coordinator A2, eros
repo) owns reading it**: Rosie only writes it, and reads `sleep.png` back for the
power key.

## Location

A directory on the SD card's FAT partition, `Paths::boot_assets`:

| Platform | Directory |
|---|---|
| eros | `/mnt/ext1/boot-assets/` (FAT partition 1, so the boot stage can read it without ext4) |
| sim | `<root>/boot-assets/` |

The directory is created on the first save. Names are lower case, 8.3-safe.

## Files

| File | Used for | Written by |
|---|---|---|
| `logo.png`, `logo.gray` | shown by the boot stage while eros starts | Settings, Boot logo |
| `sleep.png`, `sleep.gray` | shown while the device sleeps (power key) | Settings, Sleep image |

Each picture is stored twice, with the same pixels:

- **`*.png`**: 8-bit greyscale (colour type 0, bit depth 8), non-interlaced, **825 x 1200**.
- **`*.gray`**: the same pixels raw, **990000 bytes** (825 * 1200), one byte per pixel,
  row-major, no header, for a bootloader without a PNG decoder.

A missing file means "use the built-in image". Settings, "Default" deletes both files of
that kind. A reader should prefer the `.gray` file when it exists and fall back to the
PNG, and should ignore a file of the wrong size.

Files are written atomically (a `.tmp` file in the same directory, then `rename`), so a
reader never sees a half-written file; it may see the `.gray` of a new picture and the
`.png` of the old one for a moment, so it should use one of the two files, not both.

## Pixels

- **Orientation: portrait.** The image is 825 wide and 1200 high, upright, the way Rosie
  draws its screens. Row 0 is the top of the picture.
- **Grey levels: 16.** Every byte is a multiple of 17 (0, 17, ..., 255), already
  ordered-dithered (Bayer 8 x 8) by Rosie, exactly as it will appear. The reader must not
  dither, scale or gamma-correct it: `level = byte / 17` (0 black, 15 white) maps straight
  to the panel's 4-bit pixel value, or `byte` to an 8-bit framebuffer.
- Pictures that are not 825:1200 are fitted by Rosie when saving (scaled to fit with
  white bars, or scaled to fill and cropped): the file is always the full size.

## Rotation to the panel

The panel scans **1200 x 825** (landscape, 1200 per line, 825 lines). Rosie's display
code (`crates/rosie-platform/src/eros/display.rs`) rotates the portrait frame like this:

```
portrait (x, y)  ->  panel column = y, panel row = 824 - x
framebuffer[(824 - x) * stride + y] = portrait[y * 825 + x]
```

So the top edge of the picture lies along the panel's **left** column, and the left edge
of the picture along the panel's **bottom** row (the portrait image turned 90 degrees
counter-clockwise onto the landscape panel). A boot stage that draws `logo.gray` straight
into the framebuffer must do the same rotation:

```c
for (y = 0; y < 1200; y++)
    for (x = 0; x < 825; x++)
        fb[(824 - x) * stride + y] = gray[y * 825 + x];
```

## Refresh

Show either picture with one full-screen update using the 16-grey waveform (GC16, full
flash). Rosie does the same for the sleep image and waits for the panel to finish before
suspending.

## Who reads what

- Boot stage (A2): `logo.png` / `logo.gray` at start-up. It may read `sleep.*` too (for a
  shutdown picture); the format is the same.
- Rosie: writes both; on the power key it reads `sleep.png` (or `sleep.gray`), draws it,
  and suspends. Without a sleep image it draws the current book's cover and "Sleeping".
