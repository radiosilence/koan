//! An S3 bucket for the pictures the server keeps (`koan_core::gathered::pictures`),
//! where the configuration names one, with those lately served held in memory
//! so that a page of them is not a round trip each.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use futures_util::TryStreamExt as _;
use koan_core::config::{Config, PicturesConfig};
use koan_core::gathered::pictures::{Store, keep_in};
use lru::LruCache;
use object_store::aws::AmazonS3Builder;
use object_store::path::Path;
use object_store::{ClientOptions, ObjectStore, ObjectStoreExt, RetryConfig};
use tokio::runtime::Handle;

/// How long a bucket that failed is left alone. Pictures come from their sources
/// meanwhile, and nobody waits to find that it is still down.
const REST: Duration = Duration::from_secs(60);
/// Somebody waits for a read. A write is large, and nobody does.
const READ: Duration = Duration::from_secs(20);
const WRITE: Duration = Duration::from_secs(2 * 60);
/// What memory holds.
const NEAR_BYTES: usize = 64 << 20;
/// The largest of them: a full-size one would put out a page of the small.
const NEAR_LARGEST: usize = 2 << 20;

struct Bucket {
    bucket: Box<dyn ObjectStore>,
    near: Mutex<Near>,
    /// Until when it is not asked, having failed.
    resting: Mutex<Option<Instant>>,
    runtime: Handle,
}

struct Near {
    held: LruCache<String, Bytes>,
    bytes: usize,
}

impl Near {
    fn put(&mut self, key: &str, bytes: &[u8]) {
        self.remove(key);
        if bytes.len() > NEAR_LARGEST {
            return;
        }
        self.bytes += bytes.len();
        self.held.put(key.to_owned(), Bytes::copy_from_slice(bytes));
        while self.bytes > NEAR_BYTES
            && let Some((_, gone)) = self.held.pop_lru()
        {
            self.bytes -= gone.len();
        }
    }

    fn remove(&mut self, key: &str) {
        if let Some(gone) = self.held.pop(key) {
            self.bytes -= gone.len();
        }
    }
}

/// Keep pictures in the bucket the configuration names, if it names one. On the
/// runtime that is to talk to it.
pub(crate) fn set_up() {
    koan_core::gathered::pictures::serve();
    let config = &Config::cached().pictures;
    if config.bucket.trim().is_empty() {
        return;
    }
    match open(config) {
        Ok(bucket) => {
            log::info!("pictures: kept in the bucket {}", config.bucket);
            keep_in(Arc::new(Bucket::new(bucket)));
        }
        Err(e) => log::warn!("pictures: kept in a folder, for the bucket cannot be used: {e}"),
    }
}

fn open(config: &PicturesConfig) -> object_store::Result<Box<dyn ObjectStore>> {
    let region = match config.region.trim() {
        "" => "auto",
        region => region,
    };
    let endpoint = config.endpoint.trim().trim_end_matches('/');
    let mut bucket = AmazonS3Builder::new()
        .with_bucket_name(config.bucket.trim())
        .with_region(region)
        .with_access_key_id(config.key_id.trim())
        .with_secret_access_key(config.secret.trim())
        .with_retry(RetryConfig {
            max_retries: 1,
            retry_timeout: Duration::from_secs(5),
            ..Default::default()
        })
        .with_client_options(
            ClientOptions::new()
                .with_connect_timeout(Duration::from_secs(3))
                .with_timeout(WRITE)
                .with_allow_http(endpoint.starts_with("http://")),
        );
    if !endpoint.is_empty() {
        bucket = bucket.with_endpoint(endpoint);
    }
    Ok(Box::new(bucket.build()?))
}

impl Bucket {
    fn new(bucket: Box<dyn ObjectStore>) -> Self {
        Self {
            bucket,
            near: Mutex::new(Near {
                held: LruCache::unbounded(),
                bytes: 0,
            }),
            resting: Mutex::new(None),
            runtime: Handle::current(),
        }
    }

    /// `None` where there is no such picture.
    fn ask<T>(
        &self,
        patience: Duration,
        asked: impl Future<Output = object_store::Result<T>>,
    ) -> io::Result<Option<T>> {
        let resting = *self.resting.lock().unwrap_or_else(PoisonError::into_inner);
        if resting.is_some_and(|until| Instant::now() < until) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the bucket failed a moment ago",
            ));
        }
        let answer = self
            .runtime
            .block_on(async { tokio::time::timeout(patience, asked).await });
        let failure = match answer {
            Ok(Ok(answer)) => return Ok(Some(answer)),
            Ok(Err(object_store::Error::NotFound { .. })) => return Ok(None),
            Ok(Err(e)) => io::Error::other(e),
            Err(_) => io::ErrorKind::TimedOut.into(),
        };
        self.rest();
        Err(failure)
    }

    fn rest(&self) {
        *self.resting.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now() + REST);
    }

    fn memory(&self) -> std::sync::MutexGuard<'_, Near> {
        self.near.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn path(key: &str) -> Path {
    Path::from(format!("{}/{key}", key.get(..2).unwrap_or(key)))
}

impl Store for Bucket {
    fn quick(&self) -> bool {
        false
    }

    fn near(&self, key: &str) -> Option<Vec<u8>> {
        self.memory().held.get(key).map(|bytes| bytes.to_vec())
    }

    fn hold(&self, key: &str, bytes: &[u8]) {
        self.memory().put(key, bytes);
    }

    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        let read = async { self.bucket.get(&path(key)).await?.bytes().await };
        let Some(bytes) = self.ask(READ, read)? else {
            return Ok(None);
        };
        self.memory().put(key, &bytes);
        Ok(Some(bytes.into()))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        let path = path(key);
        let put = self.bucket.put(&path, bytes.to_vec().into());
        if self.ask(WRITE, put)?.is_none() {
            self.rest();
            return Err(io::Error::other("there is no such bucket"));
        }
        Ok(())
    }

    fn remove(&self, key: &str) -> io::Result<()> {
        self.memory().remove(key);
        self.ask(READ, self.bucket.delete(&path(key)))?;
        Ok(())
    }

    fn list(&self) -> io::Result<Vec<String>> {
        let there = self.bucket.list(None).map_ok(|object| object.location);
        let there: Vec<Path> = self.ask(WRITE, there.try_collect())?.unwrap_or_default();
        Ok(there
            .iter()
            .filter_map(|path| path.filename().map(str::to_owned))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_is_written_is_read_back_and_removed() {
        let bucket = Bucket::new(Box::new(object_store::memory::InMemory::new()));
        tokio::task::spawn_blocking(move || {
            assert_eq!(bucket.read("abc").unwrap(), None);
            bucket.write("abc", b"a").unwrap();
            assert_eq!(bucket.read("abc").unwrap().as_deref(), Some(&b"a"[..]));
            assert_eq!(bucket.near("abc").as_deref(), Some(&b"a"[..]));
            assert_eq!(bucket.list().unwrap(), ["abc"]);
            assert_eq!(bucket.memory().bytes, 1);
            bucket.remove("abc").unwrap();
            bucket.remove("abc").unwrap();
            assert_eq!(bucket.read("abc").unwrap(), None);
            assert_eq!(bucket.memory().bytes, 0);
        })
        .await
        .unwrap();
    }

    /// Nobody waits for one that is down more than once a minute.
    #[tokio::test]
    async fn a_bucket_that_failed_is_left_alone() {
        let config = PicturesConfig {
            // Nothing listens there.
            endpoint: "http://127.0.0.1:1".into(),
            bucket: "pictures".into(),
            key_id: "id".into(),
            secret: "secret".into(),
            ..Default::default()
        };
        let bucket = Bucket::new(open(&config).unwrap());
        tokio::task::spawn_blocking(move || {
            assert!(bucket.read("abc").is_err());
            let again = bucket.write("abc", b"a").unwrap_err();
            assert_eq!(again.to_string(), "the bucket failed a moment ago");
        })
        .await
        .unwrap();
    }

    #[test]
    fn memory_lets_go_of_what_was_served_longest_ago() {
        let mut near = Near {
            held: LruCache::unbounded(),
            bytes: 0,
        };
        let picture = vec![0; NEAR_LARGEST];
        for n in 0..=NEAR_BYTES / NEAR_LARGEST {
            near.put(&n.to_string(), &picture);
        }
        assert_eq!(near.bytes, NEAR_BYTES);
        assert!(near.held.peek("0").is_none() && near.held.peek("1").is_some());
        near.put("1", &vec![0; NEAR_LARGEST + 1]);
        assert!(near.held.peek("1").is_none(), "too large to hold");
    }
}
