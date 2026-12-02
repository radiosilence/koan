//! Telling an Apple system what a thread's work is for, so it can run what
//! nobody waits on where it costs least.
//!
//! A thread spawned without a class runs at the default one, which the
//! scheduler may put on a performance core the moment it is runnable. Work
//! classed as utility or background goes to the efficiency cores, has its
//! timers coalesced with the rest of the system's, and its disk access ranked
//! below what someone is waiting on; in Low Power Mode the system holds
//! background work back further. That is the right place for covers and
//! artists fetched ahead, a sync nobody started, downloads: never for the
//! decoder, the output, the player or anything a screen is waiting on, which
//! keep the default.
//!
//! Other systems have no such classes, and this does nothing there.

/// What a thread's work is to the person using koan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Qos {
    /// Work they asked for, or will want soon, that takes a while and is
    /// not watched moment to moment: downloads, a sync, sending what was
    /// changed here to the server.
    Utility,
    /// Work nobody asked for and nobody waits on: covers and artists fetched
    /// ahead.
    Background,
}

/// Classes the calling thread's work as `qos`, for the rest of its life.
/// Called first thing in a thread spawned for that work.
pub fn set_current(qos: Qos) {
    #[cfg(target_vendor = "apple")]
    {
        let class = match qos {
            Qos::Utility => libc::qos_class_t::QOS_CLASS_UTILITY,
            Qos::Background => libc::qos_class_t::QOS_CLASS_BACKGROUND,
        };
        // SAFETY: sets the calling thread's own class; nothing is pointed to.
        let status = unsafe { libc::pthread_set_qos_class_self_np(class, 0) };
        if status != 0 {
            log::debug!("qos: {qos:?} not set ({status})");
        }
    }
    #[cfg(not(target_vendor = "apple"))]
    let _ = qos;
}

/// `std::thread::Builder::spawn`, with the thread classed as `qos` before
/// `f` runs.
pub fn spawn<F, T>(
    builder: std::thread::Builder,
    qos: Qos,
    f: F,
) -> std::io::Result<std::thread::JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    builder.spawn(move || {
        set_current(qos);
        f()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_classed_thread_runs_its_work() {
        let builder = std::thread::Builder::new().name("koan-qos-test".into());
        let handle = spawn(builder, Qos::Background, || 6 * 7).expect("spawned");
        assert_eq!(handle.join().expect("joined"), 42);
    }
}
