# HeliLog Brand Assets

All square brand assets live in this folder so replacing the logo later only requires
updating these files (no Rust layout edits needed):

- `logo.svg` — Monochrome (`currentColor`) front-view RadioMaster TX15 mark with
  helicopter power-button nose and `L Ⓗ G` smiling display, rendered in the sidebar brand
  header (`src/ui/logo.rs`). Adapts automatically to every dark and light HeliLog theme.
- `logo-inverted.svg` — Inverted solid `currentColor` variant used automatically by
  `brand_logo` for small sizes (`<= 24px`, such as Settings theme mini-previews).
- `logo-app.svg` — Logo 700 neon (`#C4FA00`) inverted TX15 mark with carbon-black
  (`#0D0D0D`) backing and rim, used to generate the raster icons for OS taskbars, window
  switchers, and the Windows `.exe` file icon.
- `logo.png` — `256×256` RGBA PNG embedded into the binary for runtime window/taskbar
  icons (`rune::set_app_icon` in `src/main.rs`).
- `logo.ico` — Multi-resolution Windows icon (`16, 32, 48, 64, 128, 256` px) embedded
  into `helilog.exe` at build time via `build.rs`.

## Regenerating `logo.png` and `logo.ico` from `logo-app.svg`

```sh
convert -background none -density 384 assets/logo-app.svg -resize 256x256 -depth 8 PNG32:assets/logo.png
convert -background none -density 384 assets/logo-app.svg -depth 8 -define icon:auto-resize=256,128,64,48,32,16 assets/logo.ico
```
