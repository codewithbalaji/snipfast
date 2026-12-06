# SnipFast brand assets

| File | Use |
|------|-----|
| `snipfast.svg` | Full-colour app icon (256x256 viewBox). Desktop launcher, app grid, window icon, PNG/ICO export source. |
| `snipfast-symbolic.svg` | Single-colour 16x16 symbolic icon for the GNOME top bar / tray. Drawn in `#2e3436` per GNOME symbolic conventions; the shell recolours it for dark panels. |
| `snipfast-logo.svg` | Icon + "SnipFast" wordmark (860x256). Wordmark is outlined paths, no font needed. Text colour follows `prefers-color-scheme` where the viewer supports it (README on GitHub does). |

## Concept

A rounded-square tile holding four capture-frame corner brackets and a lightning bolt: capture, fast. The bolt is the only filled shape so it stays readable at 16 px.

## Colours

- Tile gradient: `#FF8F5E` (top) to `#E8590C` (bottom)
- Mark: `#FFFFFF`
- Wordmark on light: `#202020` + `#E8590C`; on dark: `#F3F3F3` + `#FF7A45`
- Brand accent in the UI: dark theme `#FF7A45`, light theme `#E8590C`
- Symbolic: `#2e3436`

## Clear space

Keep at least 1/8 of the icon width (32 px at 256 px) free on every side of the logo. Do not recolour, rotate, stretch or add effects to the tile.

## Licence

Same as the project: MIT, see the repository `LICENSE`. The wordmark outlines are derived from Inter (SIL Open Font License 1.1), which permits this use.
