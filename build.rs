// The PDF viewer renders with poppler-glib (C); link it directly.
fn main() {
    println!("cargo:rustc-link-lib=poppler-glib");
}
