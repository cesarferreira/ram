# Changelog

All notable changes to this project will be documented in this file.

## [unreleased]

### 🐛 Bug Fixes

- Show wired memory in the macOS system row even when app RSS exceeds used memory

## [0.6.0] - 2026-12-11

### 🚀 Features

- Show Ardia tab titles in process details
## [0.5.0] - 2026-12-11

### 🚀 Features

- Make install use the release recipe
- Inspect app subprocesses on Enter ([#9](https://github.com/cesarferreira/ram/issues/9))
## [0.4.2] - 2026-12-10

### 🚀 Features

- Show each app's CPU use beside its memory

### 📚 Documentation

- Record the GIF again with the CPU column

### 🎨 Styling

- Show shortcut keys in bold white
## [0.4.1] - 2026-12-10

### 🐛 Bug Fixes

- Group Firefox helpers on Linux
## [0.4.0] - 2026-12-10

### 🚀 Features

- Kill the selected app with x
- Show when a newer release is out, and add ram update
- Trust a cached newer release until ram is updated

### 🐛 Bug Fixes

- Scale app bars to the largest app, not to other or system

### 💼 Other

- Add make install-release
## [0.3.0] - 2026-12-10

### 🚀 Features

- [**breaking**] Rewrite ram in Rust

### 💼 Other

- Publish to crates.io as ram-cli

### 📚 Documentation

- Make the README install line pick the right platform

### ⚡ Performance

- Read memory without spawning ps or vm_stat each second
## [0.2.0] - 2026-12-10

### 🚀 Features

- Add make patch/minor/major release shortcuts

### 💼 Other

- Better spacing

### ⚙️ Miscellaneous Tasks

- Release v0.2.0
## [0.1.0] - 2026-12-09

### 🚀 Features

- Animated terminal memory dashboard
- Add make release with prebuilt binaries

### 🐛 Bug Fixes

- Approve scriptc native setup for npm installs
