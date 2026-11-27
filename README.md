# ACO PDF (`aco-pdf`)

A quiet PDF viewer: pages drawn by poppler (through a small, safe wrapper of its C API) as white sheets in one column, zoom and page width, go to page, search with highlighted matches, password-protected files.

Native app in Rust with GTK 4 and libadwaita: it follows the ACO theme (profile, light/dark, accent) through
aco-gtk4 without code of its own, starts on demand and keeps nothing in the background. Shared parts (app start,
dialogs, the GStreamer player) come from [aco-common](https://github.com/Akademie-Olympia/aco-common).


```bash
aco-pdf [FILE…]                 # open files, or start empty
cargo build --release          # needs gtk4 and libadwaita (the normal Arch packages)
```

Package: `aco-arch-dotfiles-pdf` (`packaging/arch/PKGBUILD`, built from source with cargo following the Arch Rust
package guidelines). [MIT licence](LICENSE).
