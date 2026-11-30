//! The kōan GUI app on the desktop.

/// Covers are decoded on the background executor's threads while a grid
/// scrolls. glibc's allocator gives each of those threads an arena of its own
/// and rarely returns what is freed in one, so on Linux the app's footprint
/// could only grow; mimalloc gives freed memory back to the system. macOS
/// takes it too, so both desktops allocate alike.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    koan_gui::launch::run();
}
