# HeliLog Brand Assets

All square brand assets live in this folder so replacing the logo later only requires
updating these files (no Rust layout edits needed):

- `logo.svg` — Monochrome (`currentColor`) square vector mark rendered inside the
  sidebar's outlined brand badge (`desktop/src/ui/logo.rs`). Automatically adapts to
  every HeliLog theme. (A multi-color SVG with explicit `fill="#..."` colors also works
  out of the box in Rune.)
- `logo-app.svg` — Full-color square app icon artwork used to generate the raster icons
  for OS taskbars, window switchers, and the Windows `.exe` file icon.
- `logo.png` — `256×256` RGBA PNG embedded into the binary for runtime window/taskbar
  icons (`rune::set_app_icon` in `desktop/src/main.rs`).
- `logo.ico` — Multi-resolution Windows icon (`16, 32, 48, 64, 128, 256` px) embedded
  into `helilog.exe` at build time via `desktop/build.rs`.

## Regenerating `logo.png` and `logo.ico` from `logo-app.svg`

```sh
convert -background none -density 384 desktop/assets/logo-app.svg -resize 256x256 -depth 8 PNG32:desktop/assets/logo.png
convert -background none -density 384 desktop/assets/logo-app.svg -depth 8 -define icon:auto-resize=256,128,64,48,32,16 desktop/assets/logo.ico
```
