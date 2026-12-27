# Squeeze — Agent Rules

Squeeze is a local video compressor for macOS (SwiftUI in the repo root, a
cross-platform egui port in `rust/`). Design rules in the next section apply
to **every** design or UI task in either codebase, alongside the general
conventions below.

## General

- All work happens on `develop`; `main` only receives merges via pull request.
- `ui/` holds the approved design mockups locally and is git-ignored — never
  commit files from it.
- Swift files are built with `swiftc` scripts (`./build.sh`), not an Xcode
  project. This Mac may only have the Command Line Tools.

## Squeeze Design System (all UI work must follow this)

One visual language for the SwiftUI app and the Rust/egui port. Reference
mockups live in `ui/` (local only); the Swift implementation in
`ContentView.swift` / `SettingsView.swift` is the source of truth for values.

### Surfaces

- Window background: `Color(NSColor.windowBackgroundColor)` — near-black in
  dark mode, never pure black. In egui use the matching dark neutral.
- Cards / panels: `Color(NSColor.controlBackgroundColor)`, corner radius **12**.
- Hairline separators: `Color(NSColor.separatorColor)` at **0.35** opacity.
- Everything sits in cards on the window background; no floating shadows.

### Accent colour

- All interactive colour comes from `settings.accent.color`
  (`ThemeAccent`: red, blue, green, orange, purple — **red is the default**).
- Never hardcode red or any accent; use the accent everywhere a selection,
  button, progress bar or icon is highlighted. The UI must look correct in
  all five accent colours and in System/Light/Dark appearance.

### Selection states

A selected card/pill is: accent border stroke (≈2pt), accent fill at **0.08**
opacity, accent-coloured title and icon. Unselected: control background fill,
`Color.primary.opacity(0.08)` stroke, `.secondary` text. Checkmark/circle
indicator on the right.

### Shape & spacing

- Corner radius: **12** cards and the primary button, **8** chips/text fields,
  **6** small controls, **3** progress-bar fill. Rounded-square icon chips for
  SF-Symbols-style glyphs.
- Full-width primary action button: accent fill, white semibold label, radius 12.
- Segmented choices (encoder, resolution) are capsule pills; the selected one
  is accent-filled with white text.

### Data display

- Size estimates are chips/capsules reading "About 70 MB" — always an estimate
  ("About"), never a promise.
- Progress: accent fill on a gray track, radius 3, with a stats row beneath
  (percent, time left, "7x realtime").
- Warning banners: amber-tinted background, warning icon left, action button
  right.
- Footer trust strip: small `.secondary` icon + text items ("Saved locally",
  "No accounts") separated by hairlines.

### Typography

- System font (SF Pro). Semibold headers, regular body, `.secondary` grey
  captions. No custom fonts.

### Copy

- Title case for buttons and headings ("Compress & Save", "Compression
  Level"); plain reassuring sentences elsewhere ("Visually lossless for most
  sharing.").
