# Boot assets: boot logo and sleep image

Rosie's Settings pages (Boot logo, Sleep image) write two pictures: the boot logo, shown
by eros's boot stage, and the sleep image, shown by Rosie. This file is the format.
Rosie only writes the boot logo; **eros (Coordinator A2) owns getting it to the boot
stage** (eros `docs/boot-logo.md`).

**The boot stage does not read the FAT.** Stage 2 has no FAT driver. During start-up,
eros's init (`eros-logo sync`, after it mounted the FAT at `/mnt/ext1`) copies
`logo.gray` into a raw logo record in the misc partition (p4), or clears that record when
the file is gone; stage 2 reads the record. So a logo saved in Rosie shows **from the
second start-up after it was saved**: the next start-up copies it, the one after shows
it. Only `logo.gray` is used; `logo.png` is for people and other tools.

## Location

A directory on the SD card's FAT partition, `Paths::boot_assets`:

| Platform | Directory |
|---|---|
| eros | `/mnt/ext1/boot-assets/` (the SD card's FAT partition) |
| sim | `<root>/boot-assets/` |

Rosie creates the directory itself at start-up (eros's FAT tools only make 8.3 names,
and `boot-assets` is not one). File names are lower case and 8.3-safe.

## Files

| File | Used for | Written by |
|---|---|---|
| `logo.png`, `logo.gray` | boot logo: `logo.gray` is copied into the misc partition by eros's init, stage 2 shows it | Settings, Boot logo |
| `sleep.png`, `sleep.gray` | shown while the device sleeps (power key) | Settings, Sleep image |

Each picture is stored twice, with the same pixels:

- **`*.png`**: 8-bit greyscale (colour type 0, bit depth 8), non-interlaced, **825 x 1200**.
- **`*.gray`**: the same pixels raw, **990000 bytes** (825 * 1200), one byte per pixel,
  row-major, no header. eros's boot path uses only this one.

A missing file means "use the built-in image". Settings, "Default" deletes both files of
that kind (for the logo, eros's init then clears the record at the next start-up). A
reader should prefer the `.gray` file and ignore a file of the wrong size.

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
code (`rosie-sdk/crates/rosie-platform/src/eros/display.rs`) rotates the portrait frame like this:

```
portrait (x, y)  ->  panel column = y, panel row = 824 - x
framebuffer[(824 - x) * stride + y] = portrait[y * 825 + x]
```

So the top edge of the picture lies along the panel's **left** column, and the left edge
of the picture along the panel's **bottom** row (the portrait image turned 90 degrees
counter-clockwise onto the landscape panel). Stage 2 (`boot/stage2/logo.c` in eros) draws the
logo record with the same rotation:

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

- eros init (A2): `eros-logo sync /mnt/ext1/boot-assets/logo.gray` at every start-up
  copies the file into the misc partition's logo record (or clears it).
- Stage 2 (A2): reads the logo record, never the FAT.
- Rosie: writes both; on the power key it reads `sleep.png` (or `sleep.gray`), draws it,
  and suspends. Without a sleep image it draws the current book's cover and "Sleeping".
