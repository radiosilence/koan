//! Updating a sandboxed Mac app: an XPC service inside its bundle, not
//! sandboxed itself, which fetches, checks and stages a release and swaps it
//! in once the app has quit.
//!
//! The service takes nothing from the app but which of its channels to look
//! at, and whether an older release was asked for. The repository, the
//! signing identifier and the team are fixed in its binary, the bundle it
//! replaces is the one it is in, and the process it waits for is the one the
//! system says is at the other end. What it installs is signed by that team
//! with that identifier, and is either newer than the app it came with or
//! the latest release.
//!
//! The service's binary is a `main` that calls `run`. It goes in the app at
//! `Contents/XPCServices/<id>.xpc/Contents/MacOS/<executable>`, beside an
//! `Info.plist` naming its `CFBundleIdentifier` (`<id>`),
//! `CFBundleExecutable`, `CFBundlePackageType` (`XPC!`) and `XPCService`
//! (`{ ServiceType = Application }`). It is signed before the app, with the
//! app's Developer ID and the hardened runtime and without the sandbox
//! entitlement; the app needs no entitlement to reach it.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use block2::{Block, RcBlock};

use crate::finish::{self, Finish};
use crate::install::{self, Install};
use crate::release::{self, Choice};
use crate::{Channel, Product};

/// What the service is built for.
#[derive(Clone, Copy, Debug)]
pub struct Helper {
    /// The same product the app gives its updater.
    pub product: Product,
    /// The app's signing identifier: `cc.blit.koan.desktop`.
    pub app_id: &'static str,
    /// The team the app is signed by.
    pub team: &'static str,
}

/// How often progress is reported to the app, and how soon the service hears
/// that a download is not wanted.
const REPORT: Duration = Duration::from_millis(100);

// What can be asked, and the fields of a question, an answer and a report.
const OP: &CStr = c"op";
const DETECT: &str = "detect";
const STAGE: &str = "stage";
const DROP: &str = "drop";
const LEAVE: &str = "leave";
const FAILURE: &str = "failure";
const ERROR: &CStr = c"error";
const TOLD: &CStr = c"told";
const SOURCE: &CStr = c"source";
const MAIN: &CStr = c"main";
const BACK: &CStr = c"back";
const ASK: &CStr = c"ask";
const VERSION: &CStr = c"version";
const RELAUNCH: &CStr = c"relaunch";
const WRITTEN: &CStr = c"written";
const TOTAL: &CStr = c"total";

type Raw = *mut c_void;
type Handler = Block<dyn Fn(Raw)>;

unsafe extern "C" {
    static _xpc_type_dictionary: c_void;
    fn xpc_main(handler: unsafe extern "C" fn(Raw)) -> !;
    fn xpc_get_type(object: Raw) -> *const c_void;
    fn xpc_retain(object: Raw) -> Raw;
    fn xpc_release(object: Raw);
    fn xpc_transaction_begin();
    fn xpc_transaction_end();
    fn xpc_connection_create(name: *const c_char, queue: Raw) -> Raw;
    fn xpc_connection_set_event_handler(connection: Raw, handler: &Handler);
    fn xpc_connection_set_peer_code_signing_requirement(
        connection: Raw,
        requirement: *const c_char,
    ) -> c_int;
    fn xpc_connection_resume(connection: Raw);
    fn xpc_connection_cancel(connection: Raw);
    fn xpc_connection_get_pid(connection: Raw) -> libc::pid_t;
    fn xpc_connection_send_message(connection: Raw, message: Raw);
    fn xpc_connection_send_message_with_reply_sync(connection: Raw, message: Raw) -> Raw;
    fn xpc_dictionary_create(keys: *const c_void, values: *const c_void, count: usize) -> Raw;
    fn xpc_dictionary_create_reply(message: Raw) -> Raw;
    fn xpc_dictionary_set_string(message: Raw, key: *const c_char, value: *const c_char);
    fn xpc_dictionary_get_string(message: Raw, key: *const c_char) -> *const c_char;
    fn xpc_dictionary_set_bool(message: Raw, key: *const c_char, value: bool);
    fn xpc_dictionary_get_bool(message: Raw, key: *const c_char) -> bool;
    fn xpc_dictionary_set_uint64(message: Raw, key: *const c_char, value: u64);
    fn xpc_dictionary_get_uint64(message: Raw, key: *const c_char) -> u64;
}

/// An XPC object, held by a reference of its own.
struct Object(Raw);

// SAFETY: XPC objects count their references atomically, and a connection
// may be used from any thread; a dictionary is written by one thread before
// it is sent.
unsafe impl Send for Object {}
unsafe impl Sync for Object {}

impl Object {
    /// `raw`, only borrowed, with a reference taken.
    ///
    /// # Safety
    /// `raw` is a live XPC object.
    unsafe fn retain(raw: Raw) -> Self {
        // SAFETY: the caller's.
        Self(unsafe { xpc_retain(raw) })
    }

    fn message() -> Self {
        // SAFETY: an empty dictionary takes no keys or values.
        Self(unsafe { xpc_dictionary_create(std::ptr::null(), std::ptr::null(), 0) })
    }

    fn asking(op: &str) -> Self {
        Self::message().text(OP, op)
    }

    fn text(self, key: &CStr, value: &str) -> Self {
        let value = CString::new(value.replace('\0', "")).unwrap_or_default();
        // SAFETY: a dictionary, and strings it copies.
        unsafe { xpc_dictionary_set_string(self.0, key.as_ptr(), value.as_ptr()) };
        self
    }

    fn flag(self, key: &CStr, value: bool) -> Self {
        // SAFETY: a dictionary, and a key it copies.
        unsafe { xpc_dictionary_set_bool(self.0, key.as_ptr(), value) };
        self
    }

    fn count(self, key: &CStr, value: u64) -> Self {
        // SAFETY: a dictionary, and a key it copies.
        unsafe { xpc_dictionary_set_uint64(self.0, key.as_ptr(), value) };
        self
    }

    /// A dictionary, rather than the connection's end or an error.
    fn is_message(&self) -> bool {
        // SAFETY: every XPC object has a type.
        unsafe { xpc_get_type(self.0) == &raw const _xpc_type_dictionary }
    }

    fn get_text(&self, key: &CStr) -> Option<String> {
        if !self.is_message() {
            return None;
        }
        // SAFETY: a dictionary, which the string lives as long as.
        unsafe {
            let text = xpc_dictionary_get_string(self.0, key.as_ptr());
            (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().into_owned())
        }
    }

    fn get_flag(&self, key: &CStr) -> bool {
        // SAFETY: a dictionary.
        self.is_message() && unsafe { xpc_dictionary_get_bool(self.0, key.as_ptr()) }
    }

    fn get_count(&self, key: &CStr) -> u64 {
        if !self.is_message() {
            return 0;
        }
        // SAFETY: a dictionary.
        unsafe { xpc_dictionary_get_uint64(self.0, key.as_ptr()) }
    }

    /// Sends `message` down this connection.
    fn send(&self, message: &Object) {
        // SAFETY: called on connections alone, with a message.
        unsafe { xpc_connection_send_message(self.0, message.0) };
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: the reference this holds.
        unsafe { xpc_release(self.0) };
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

static HELPER: OnceLock<Helper> = OnceLock::new();

/// The staging under way or done, replaced by the next. While there is one
/// the service holds a transaction, so that the system does not end it for
/// being idle and lose what it staged.
struct Staging {
    wanted: Arc<AtomicBool>,
    /// The version staged and where.
    staged: Option<(String, PathBuf)>,
}

static CURRENT: Mutex<Option<Staging>> = Mutex::new(None);

/// Replaces the staging, dropping the one before.
fn settle(next: Option<Staging>) {
    let mut current = locked(&CURRENT);
    if next.is_some() {
        // SAFETY: ended below as this staging goes.
        unsafe { xpc_transaction_begin() };
    }
    if let Some(before) = std::mem::replace(&mut *current, next) {
        before.wanted.store(false, Ordering::Relaxed);
        // SAFETY: begun as this staging came.
        unsafe { xpc_transaction_end() };
    }
}

/// The service's `main`: answers the app it is in until the system ends it.
/// Started again to finish an update, it does that and exits.
pub fn run(helper: Helper) -> ! {
    finish::enter(None);
    let _ = HELPER.set(helper);
    // SAFETY: called once, from the main thread.
    unsafe { xpc_main(accept) }
}

/// A connection from the app. The system lets nothing outside the bundle
/// reach a service in it; the requirement holds the other end to the app.
unsafe extern "C" fn accept(peer: Raw) {
    let held = HELPER
        .get()
        .and_then(|h| CString::new(install::requirement(h.app_id, h.team)).ok())
        // SAFETY: `peer` is a new connection, not yet resumed.
        .is_some_and(|requirement| unsafe {
            xpc_connection_set_peer_code_signing_requirement(peer, requirement.as_ptr()) == 0
        });
    let address = peer.expose_provenance();
    let handler = RcBlock::new(move |event: Raw| {
        // SAFETY: the handler borrows the event, and runs only while its
        // connection is alive.
        let (event, peer) = unsafe {
            (
                Object::retain(event),
                Object::retain(std::ptr::with_exposed_provenance_mut(address)),
            )
        };
        if event.is_message() {
            answer(event, peer);
        } else {
            // The app is gone: nothing it asked for is wanted.
            settle(None);
        }
    });
    // SAFETY: the connection copies the block. It has to be resumed before
    // it can be cancelled.
    unsafe {
        xpc_connection_set_event_handler(peer, &handler);
        xpc_connection_resume(peer);
        if !held {
            xpc_connection_cancel(peer);
        }
    }
}

/// Answers on a thread of its own: staging takes as long as its download,
/// and a drop must be heard meanwhile.
fn answer(message: Object, peer: Object) {
    let Some(helper) = HELPER.get() else {
        return;
    };
    let op = message.get_text(OP).unwrap_or_default();
    if op == DROP {
        settle(None);
        return;
    }
    // Set before the next message is read, so that a drop finds it.
    let wanted = Arc::new(AtomicBool::new(true));
    if op == STAGE {
        settle(Some(Staging {
            wanted: wanted.clone(),
            staged: None,
        }));
    }
    let spawned = std::thread::Builder::new()
        .name("update".into())
        .spawn(move || {
            // SAFETY: a message; null where no reply was asked for.
            let reply = unsafe { xpc_dictionary_create_reply(message.0) };
            if reply.is_null() {
                return;
            }
            let reply = Object(reply);
            let reply = match op.as_str() {
                DETECT => match installed(helper) {
                    Install::Bundle { .. } => reply,
                    Install::Told(why) => reply.text(TOLD, &why),
                    _ => reply.flag(SOURCE, true),
                },
                STAGE => match stage(helper, &message, &peer, &wanted) {
                    Ok(version) => reply.text(VERSION, &version),
                    Err(e) => reply.text(ERROR, &e),
                },
                LEAVE => match leave(helper, &message, &peer) {
                    Ok(()) => reply,
                    Err(e) => reply.text(ERROR, &e),
                },
                FAILURE => match finish::take(&failure_file(helper)) {
                    Some(why) => reply.text(TOLD, &why),
                    None => reply,
                },
                _ => reply.text(ERROR, "the app's updater does not know the question"),
            };
            peer.send(&reply);
        });
    if let Err(e) = spawned {
        log::warn!("updates: could not start a thread: {e}");
    }
}

/// The app this service is in, from
/// `App.app/Contents/XPCServices/x.xpc/Contents/MacOS/x`.
fn app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    app_around(&exe)
}

fn app_around(exe: &Path) -> Option<PathBuf> {
    let app = exe.ancestors().nth(6)?;
    app.extension()
        .is_some_and(|e| e == "app")
        .then(|| app.to_path_buf())
}

/// The service's own cache, out of a sandboxed app's reach.
fn cache(helper: &Helper) -> PathBuf {
    std::env::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Library/Caches")
        .join(format!("{}.updater", helper.app_id))
}

fn failure_file(helper: &Helper) -> PathBuf {
    cache(helper).join("failure")
}

/// How the app was installed, which the sandbox keeps from the app itself.
fn installed(helper: &Helper) -> Install {
    let Some(app) = app() else {
        return Install::Source;
    };
    match install::detect_bundle(&helper.product, app) {
        // Signed as something else: not this service's to replace.
        Install::Bundle { id, team, .. } if id != helper.app_id || team != helper.team => {
            Install::Source
        }
        install => install,
    }
}

fn stage(
    helper: &Helper,
    message: &Object,
    peer: &Object,
    wanted: &Arc<AtomicBool>,
) -> Result<String, String> {
    let Install::Bundle { .. } = installed(helper) else {
        return Err("this copy does not replace itself".into());
    };
    let channel = if message.get_flag(MAIN) {
        Channel::Main
    } else {
        Channel::Stable
    };
    let release = match release::look(&helper.product, channel).map_err(|e| e.to_string())? {
        Choice::Newer(release) => release,
        Choice::Back(release) if message.get_flag(BACK) => release,
        _ => return Err("there is nothing newer to install".into()),
    };
    let mut sent: Option<Instant> = None;
    let progress = |written: u64, total: Option<u64>| {
        let now = Instant::now();
        if sent.is_none_or(|sent| now.duration_since(sent) >= REPORT) || total == Some(written) {
            sent = Some(now);
            peer.send(
                &Object::message()
                    .count(WRITTEN, written)
                    .count(TOTAL, total.unwrap_or(0)),
            );
        }
    };
    let at = install::stage_bundle(
        &helper.product,
        helper.app_id,
        helper.team,
        &release,
        &cache(helper),
        wanted,
        progress,
    )?;
    match locked(&CURRENT).as_mut() {
        Some(staging) if Arc::ptr_eq(&staging.wanted, wanted) => {
            staging.staged = Some((release.version.clone(), at));
            Ok(release.version)
        }
        _ => Err(release::UpdateError::Dropped.to_string()),
    }
}

/// Starts the process that finishes once the app, at the other end of
/// `peer`, has exited.
fn leave(helper: &Helper, message: &Object, peer: &Object) -> Result<(), String> {
    let staged = message
        .get_text(VERSION)
        .map(|version| {
            locked(&CURRENT)
                .as_ref()
                .and_then(|c| c.staged.clone())
                .filter(|(staged, _)| *staged == version)
                .map(|(_, at)| at)
                .ok_or_else(|| format!("{version} is no longer there to install"))
        })
        .transpose()?;
    let app = app().ok_or("the updater is not in an app")?;
    // SAFETY: a connection.
    let pid = unsafe { xpc_connection_get_pid(peer.0) };
    let put_back = message
        .get_flag(BACK)
        .then(|| executable(pid, &app))
        .transpose()?;
    Finish {
        pid: pid.unsigned_abs(),
        target: app,
        staged,
        put_back,
        ask: message.get_flag(ASK),
        relaunch: message.get_flag(RELAUNCH),
        failure: failure_file(helper),
    }
    .start(&std::env::current_exe().map_err(|e| e.to_string())?)
}

/// The executable of `app` that process `pid` runs.
fn executable(pid: libc::pid_t, app: &Path) -> Result<PathBuf, String> {
    use std::os::unix::ffi::OsStringExt as _;
    const SIZE: u32 = 4096;
    let mut path = vec![0u8; SIZE as usize];
    // SAFETY: a buffer of the size given.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), SIZE) };
    path.truncate(usize::try_from(length).unwrap_or(0));
    let path = PathBuf::from(std::ffi::OsString::from_vec(path));
    let ours = std::fs::canonicalize(app)
        .ok()
        .zip(std::fs::canonicalize(&path).ok())
        .is_some_and(|(app, exe)| exe.starts_with(app));
    ours.then_some(path)
        .ok_or_else(|| "the app asking is not the one its updater is in".into())
}

/// The app's side.
pub(crate) mod client {
    use super::*;

    type Report = Box<dyn FnMut(u64, Option<u64>) + Send>;

    /// The connection to the service, kept for the app's life: the service
    /// drops what it staged when it ends.
    struct Connection {
        connection: Object,
        report: Arc<Mutex<Option<Report>>>,
    }

    static CONNECTION: OnceLock<Connection> = OnceLock::new();

    fn connection(service: &str) -> &'static Connection {
        CONNECTION.get_or_init(|| {
            let name = CString::new(service).unwrap_or_default();
            // SAFETY: a C string; without a queue, the system's own.
            let connection =
                Object(unsafe { xpc_connection_create(name.as_ptr(), std::ptr::null_mut()) });
            let report: Arc<Mutex<Option<Report>>> = Arc::default();
            let hearing = report.clone();
            let handler = RcBlock::new(move |event: Raw| {
                // SAFETY: the handler borrows the event.
                let event = unsafe { Object::retain(event) };
                if !event.is_message() {
                    return;
                }
                if let Some(report) = locked(&hearing).as_mut() {
                    let total = event.get_count(TOTAL);
                    report(event.get_count(WRITTEN), (total > 0).then_some(total));
                }
            });
            // SAFETY: the connection copies the block.
            unsafe {
                xpc_connection_set_event_handler(connection.0, &handler);
                xpc_connection_resume(connection.0);
            }
            Connection { connection, report }
        })
    }

    /// Asks, and waits for the answer.
    fn ask(service: &str, message: Object) -> Result<Object, String> {
        let connection = &connection(service).connection;
        // SAFETY: a connection and a message; the reply is this caller's.
        let reply =
            Object(unsafe { xpc_connection_send_message_with_reply_sync(connection.0, message.0) });
        if !reply.is_message() {
            return Err("the app's updater did not answer".into());
        }
        match reply.get_text(ERROR) {
            Some(why) => Err(why),
            None => Ok(reply),
        }
    }

    pub fn detect(service: &'static str) -> Install {
        match ask(service, Object::asking(DETECT)) {
            Ok(reply) if reply.get_flag(SOURCE) => Install::Source,
            Ok(reply) => reply
                .get_text(TOLD)
                .map_or(Install::Helper(service), Install::Told),
            Err(why) => Install::Told(format!("This copy cannot replace itself: {why}.")),
        }
    }

    pub fn stage(
        service: &str,
        channel: Channel,
        back: bool,
        wanted: &AtomicBool,
        progress: impl FnMut(u64, Option<u64>) + Send + 'static,
    ) -> Result<String, String> {
        let connection = connection(service);
        *locked(&connection.report) = Some(Box::new(progress));
        let question = Object::asking(STAGE)
            .flag(MAIN, channel == Channel::Main)
            .flag(BACK, back);
        let done = AtomicBool::new(false);
        let reply = std::thread::scope(|scope| {
            // The answer comes only once the download ends, so one no longer
            // wanted is dropped from beside it.
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    if !wanted.load(Ordering::Relaxed) {
                        connection.connection.send(&Object::asking(DROP));
                        return;
                    }
                    std::thread::sleep(REPORT);
                }
            });
            let reply = ask(service, question);
            done.store(true, Ordering::Relaxed);
            reply
        });
        *locked(&connection.report) = None;
        reply?
            .get_text(VERSION)
            .ok_or_else(|| "the app's updater did not say what it fetched".into())
    }

    pub fn leave(
        service: &str,
        version: Option<&str>,
        put_back: bool,
        ask_first: bool,
        relaunch: bool,
    ) -> Result<(), String> {
        let question = Object::asking(LEAVE)
            .flag(BACK, put_back)
            .flag(ASK, ask_first)
            .flag(RELAUNCH, relaunch);
        let question = match version {
            Some(version) => question.text(VERSION, version),
            None => question,
        };
        ask(service, question).map(drop)
    }

    pub fn take_failure(service: &str) -> Option<String> {
        ask(service, Object::asking(FAILURE)).ok()?.get_text(TOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::app_around;
    use std::path::Path;

    #[test]
    fn finds_the_app_a_service_is_in() {
        let exe = "/Applications/App.app/Contents/XPCServices/x.xpc/Contents/MacOS/x";
        assert_eq!(
            app_around(Path::new(exe)).as_deref(),
            Some(Path::new("/Applications/App.app"))
        );
        assert_eq!(app_around(Path::new("/a/target/debug/x")), None);
    }
}
