//! The downloads list as a feed (decision 052): the engine checks it and sends it only
//! when something changed, so a client needs no timer of its own.

use std::sync::Arc;
use std::time::Duration;

use duckly_model::DownloadInfo;
use duckly_ports::Downloads;
use tokio::sync::watch;

/// How often the engine looks. librqbit reports no events, so the engine polls; the
/// client only sees changes.
pub const FEED_EVERY: Duration = Duration::from_secs(1);

/// The downloads list, updated by the engine. Dropping it stops the updates.
pub struct DownloadsFeed {
    rx: watch::Receiver<Arc<Vec<DownloadInfo>>>,
}

impl DownloadsFeed {
    /// Starts a feed: the first value comes at once, then one per change.
    pub(crate) fn start(downloads: Arc<dyn Downloads>, every: Duration) -> Self {
        let (tx, rx) = watch::channel(Arc::new(Vec::new()));
        tokio::spawn(async move {
            let mut first = true;
            loop {
                let list = downloads.list().await;
                let changed = first || **tx.borrow() != list;
                first = false;
                if changed && tx.send(Arc::new(list)).is_err() {
                    break; // nobody listens any more
                }
                tokio::select! {
                    () = tokio::time::sleep(every) => {}
                    () = tx.closed() => break,
                }
            }
        });
        Self { rx }
    }

    /// Waits for the next list; `None` when the engine stopped.
    pub async fn next(&mut self) -> Option<Arc<Vec<DownloadInfo>>> {
        self.rx.changed().await.ok()?;
        Some(self.rx.borrow_and_update().clone())
    }

    /// The latest list without waiting (empty until the first look).
    pub fn current(&self) -> Arc<Vec<DownloadInfo>> {
        self.rx.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use duckly_ports::DownloadError;

    use super::*;

    #[derive(Default)]
    struct Changing {
        list: Mutex<Vec<DownloadInfo>>,
        looks: AtomicUsize,
    }

    #[async_trait]
    impl Downloads for Changing {
        async fn list(&self) -> Vec<DownloadInfo> {
            self.looks.fetch_add(1, Ordering::SeqCst);
            self.list.lock().expect("lock").clone()
        }
        async fn set_keep(&self, _: &str, _: bool) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn set_seeding(&self, _: &str, _: bool) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn remove(&self, _: &str) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn set_paused(&self, _: &str, _: bool) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn source(&self, _: &str) -> Result<duckly_ports::DownloadSource, DownloadError> {
            Err(DownloadError::NotFound)
        }
    }

    fn item(downloaded: u64) -> DownloadInfo {
        DownloadInfo {
            id: "h".to_string(),
            title: None,
            name: None,
            size: 100,
            downloaded,
            uploaded: 0,
            complete: false,
            kept: false,
            seeding: false,
            paused: false,
            watching: false,
            activity: duckly_model::DownloadActivity::default(),
            video: None,
        }
    }

    #[tokio::test]
    async fn only_changes_are_sent_and_dropping_stops_the_looking() {
        let source = Arc::new(Changing::default());
        source.list.lock().expect("lock").push(item(10));
        let mut feed = DownloadsFeed::start(source.clone(), Duration::from_millis(10));

        let first = feed.next().await.expect("a first list");
        assert_eq!(first.first().map(|d| d.downloaded), Some(10));
        let quiet = tokio::time::timeout(Duration::from_millis(80), feed.next()).await;
        assert!(quiet.is_err(), "nothing changed, nothing sent");

        source.list.lock().expect("lock")[0].downloaded = 50;
        let next = tokio::time::timeout(Duration::from_secs(2), feed.next())
            .await
            .expect("a change arrives")
            .expect("engine runs");
        assert_eq!(next.first().map(|d| d.downloaded), Some(50));
        assert_eq!(feed.current().first().map(|d| d.downloaded), Some(50));

        drop(feed);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let looks = source.looks.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            source.looks.load(Ordering::SeqCst),
            looks,
            "stopped looking"
        );
    }
}
