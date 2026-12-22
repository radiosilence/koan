//! An S3 bucket for the pictures the server keeps (`koan_core::gathered::pictures`),
//! where the configuration names one, with those lately served held in memory
//! so that a page of them is not a round trip each.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Bytes;
use koan_core::config::{Config, PicturesConfig};
use koan_core::gathered::pictures::{Store, keep_in};
use lru::LruCache;
use object_store::aws::AmazonS3Builder;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt};
use tokio::runtime::Handle;

/// What memory holds.
const NEAR_BYTES: usize = 64 << 20;
/// The largest of them: a full-size one would put out a page of the small.
const NEAR_LARGEST: usize = 2 << 20;

struct Bucket {
    bucket: Box<dyn ObjectStore>,
    near: Mutex<Near>,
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
        .with_allow_http(endpoint.starts_with("http://"));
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
            runtime: Handle::current(),
        }
    }

    fn near(&self) -> std::sync::MutexGuard<'_, Near> {
        self.near.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn path(key: &str) -> Path {
    Path::from(format!("{}/{key}", key.get(..2).unwrap_or(key)))
}

impl Store for Bucket {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        if let Some(bytes) = self.near().held.get(key) {
            return Ok(Some(bytes.to_vec()));
        }
        let read = async { self.bucket.get(&path(key)).await?.bytes().await };
        match self.runtime.block_on(read) {
            Ok(bytes) => {
                self.near().put(key, &bytes);
                Ok(Some(bytes.into()))
            }
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(io::Error::other(e)),
        }
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        let path = path(key);
        let put = self.bucket.put(&path, bytes.to_vec().into());
        self.runtime.block_on(put).map_err(io::Error::other)?;
        self.near().put(key, bytes);
        Ok(())
    }

    fn remove(&self, key: &str) -> io::Result<()> {
        self.near().remove(key);
        match self.runtime.block_on(self.bucket.delete(&path(key))) {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(e) => Err(io::Error::other(e)),
        }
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
            // From the bucket itself, after a restart.
            bucket.near().remove("abc");
            assert_eq!(bucket.read("abc").unwrap().as_deref(), Some(&b"a"[..]));
            assert_eq!(bucket.near().bytes, 1);
            bucket.remove("abc").unwrap();
            bucket.remove("abc").unwrap();
            assert_eq!(bucket.read("abc").unwrap(), None);
            assert_eq!(bucket.near().bytes, 0);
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
