//! What changes on its own, and telling the open pages that show it.
//!
//! A part of a page follows a [`Topic`], and is read, drawn and sent again,
//! without the page around it, once that has changed. What writes here tells
//! no page: it rings one of four signals (the job registry's, the cover
//! cache's, the gathered store's, the play histories'), and [`tell`] says what
//! each was about.

use std::sync::Arc;
use std::time::Duration;

use askamastar::Topics;
use koan_core::db::connection::DbError;
use koan_core::db::pool::Pool;
use koan_core::db::queries::gathered::{
    GatheredPosition, gathered_after, gathered_position, gathered_subjects,
};
use koan_core::signal::gathered_written;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch::Receiver;
use tokio::time::sleep;

use super::parts::about::Subject;
use super::{Logged, UiState};
use crate::clients;
use crate::share::blocking;

#[derive(Clone, Hash)]
pub(super) enum Topic {
    /// The scan that runs, or the last that did.
    Scan,
    /// The covers kept, and the warm that makes them.
    Covers,
    /// What the library counts, which moves as a scan does.
    Counts,
    /// What has been gathered on one artist or album.
    Gathered(Subject),
    /// What the account of this name has played.
    History(String),
}

/// The least time between two tellings of what moves without pause: a warm
/// moves the covers thousands of times, and reading a library for the first
/// time stores something every second for hours.
const PACE: Duration = Duration::from_secs(1);

/// The same for the covers, whose directory is listed to say what it holds.
const COVERS_PACE: Duration = Duration::from_secs(5);

/// Rows of what was gathered read at once.
const ROWS: usize = 100;

/// Tells `ui`'s open pages of what each signal rings for from here on.
pub(super) fn tell(ui: &UiState) -> impl Future<Output = ()> + use<> {
    let topics = ui.topics.clone();
    let (scans, counts) = (ui.jobs.subscribe(), ui.jobs.subscribe());
    let covers = ui.covers.subscribe();
    let written = gathered_written().subscribe();
    let histories = clients::histories();
    let pool = ui.pool.clone();
    let told = pool
        .get()
        .and_then(|db| gathered_position(&db.conn))
        .logged()
        .flatten();
    async move {
        // Each ends with what rings it.
        tokio::select! {
            () = tell_of(&topics, Topic::Scan, scans, Duration::ZERO) => {}
            () = tell_of(&topics, Topic::Counts, counts, PACE) => {}
            () = tell_of(&topics, Topic::Covers, covers, COVERS_PACE) => {}
            () = tell_gathered(&topics, written, pool, told) => {}
            () = tell_histories(&topics, histories) => {}
        }
    }
}

/// Tells of `topic` as `signal` rings: at once, and then no more than once in
/// `pace`.
async fn tell_of(topics: &Topics<Topic>, topic: Topic, mut signal: Receiver<u64>, pace: Duration) {
    while signal.changed().await.is_ok() {
        topics.changed([topic.clone()]);
        sleep(pace).await;
    }
}

async fn tell_gathered(
    topics: &Topics<Topic>,
    mut written: Receiver<u64>,
    pool: Arc<Pool>,
    mut told: Option<GatheredPosition>,
) {
    while written.changed().await.is_ok() {
        let (pool, since) = (pool.clone(), told.clone());
        let read = blocking(move || gathered_since(&pool, since).logged());
        if let Some((subjects, position)) = read.await {
            topics.changed(subjects.into_iter().map(Topic::Gathered));
            told = position;
        }
        sleep(PACE).await;
    }
}

async fn tell_histories(topics: &Topics<Topic>, mut histories: broadcast::Receiver<String>) {
    loop {
        match histories.recv().await {
            Ok(username) => topics.changed([Topic::History(username)]),
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

/// Whom something was stored about after `since`, and how far that is.
fn gathered_since(
    pool: &Pool,
    mut since: Option<GatheredPosition>,
) -> Result<(Vec<Subject>, Option<GatheredPosition>), DbError> {
    let db = pool.get()?;
    let read = db.conn.unchecked_transaction()?;
    let mut subjects = Vec::new();
    loop {
        let page = gathered_after(&read, since.as_ref(), ROWS)?;
        for row in &page.rows {
            let ids = gathered_subjects(&read, row.kind, &row.uid)?;
            subjects.extend(ids.into_iter().map(|id| Subject::new(row.kind, id)));
        }
        since = page.position;
        if !page.more {
            return Ok((subjects, since));
        }
    }
}
