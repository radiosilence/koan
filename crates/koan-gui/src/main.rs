//! The kōan GUI app on the desktop.

/// Covers are decoded on the background executor's threads while a grid
/// scrolls. glibc's allocator gives each of those threads an arena of its own
/// and rarely returns what is freed in one, so on Linux the app's footprint
/// could only grow; mimalloc gives freed memory back to the system. macOS
/// takes it too, so both desktops allocate alike.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // mimalloc returns what is freed only as later allocations come round to
    // it, so an app gone quiet after a scroll would keep what its covers had
    // held. With no delay, memory goes back as it is freed. On Linux that costs
    // a page fault for each page used again, and has not been measured, so
    // there the delay is mimalloc's own. `MIMALLOC_PURGE_DELAY` overrides both.
    #[cfg(target_os = "macos")]
    // SAFETY: sets an option, before any other thread starts.
    unsafe {
        mimalloc::sys::mi_option_set_default(mimalloc::sys::mi_option_purge_delay, 0);
    }
    koan_gui::launch::run();
}
