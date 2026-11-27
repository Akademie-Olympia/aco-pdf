# ACO PDF (`aco-pdf`)

A PDF viewer with a scrolling document, a page thumbnail sidebar and support for password-protected files.
Jump by page number, with the navigation buttons or by selecting a thumbnail. Search counts and highlights
individual matches, including multiple matches on the same page.

| Shortcut | Action |
| --- | --- |
| F9 | Toggle page thumbnails |
| Ctrl+0 / Ctrl+9 / Ctrl+1 | Fit width / fit page / original size |
| Ctrl+F, Enter | Find text |
| F3 / Shift+F3 | Next / previous match |

Native app in Rust with GTK 4 and libadwaita: it follows the ACO theme (profile, light/dark, accent) through
aco-gtk4 without code of its own, starts on demand and keeps nothing in the background. Shared parts (app start and
dialogs) come from [aco-common](https://github.com/Akademie-Olympia/aco-common).


```bash
aco-pdf [FILE…]                 # open files, or start empty
cargo build --release          # needs gtk4 and libadwaita (the normal Arch packages)
```

Package: `aco-arch-dotfiles-pdf` (`packaging/arch/PKGBUILD`, built from source with cargo following the Arch Rust
package guidelines). [MIT licence](LICENSE).
