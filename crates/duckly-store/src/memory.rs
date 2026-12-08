//! `MemoryStore`: keeps everything in memory. For tests and for running without a disk.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use duckly_model::{LibraryItem, Preferences, ProviderId, VideoRef};
use duckly_ports::{
    Progress, Store, StoreError, StoreOp, StoreSnapshot, StoredProvider, StreamMemory,
};

use crate::MEMORY_LIMIT;

#[derive(Debug, Default)]
struct Inner {
    providers: BTreeMap<ProviderId, StoredProvider>,
    progress: BTreeMap<VideoRef, Progress>,
    memory: Vec<StreamMemory>,
    preferences: Option<Preferences>,
    /// Most recently added first.
    library: Vec<LibraryItem>,
}

/// A store that forgets everything when dropped.
#[derive(Debug, Default)]
pub struct MemoryStore {
    inner: Mutex<Inner>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, StoreError> {
        self.inner
            .lock()
            .map_err(|_| StoreError("memory store lock poisoned".to_string()))
    }
}

fn apply(inner: &mut Inner, op: StoreOp) {
    match op {
        StoreOp::UpsertProvider(p) => {
            inner.providers.insert(p.descriptor.id.clone(), p);
        }
        StoreOp::RemoveProvider(id) => {
            inner.providers.remove(&id);
        }
        StoreOp::SetProviderEnabled(id, enabled) => {
            if let Some(p) = inner.providers.get_mut(&id) {
                p.enabled = enabled;
            }
        }
        StoreOp::SetProviderOrder(order) => {
            for (position, id) in order.iter().enumerate() {
                if let Some(p) = inner.providers.get_mut(id) {
                    p.position = u32::try_from(position).unwrap_or(u32::MAX);
                }
            }
        }
        StoreOp::UpsertProgress(mut progress) => {
            if let Some(old) = inner.progress.get(&progress.video) {
                progress.media = progress.media.or_else(|| old.media.clone());
                progress.title = progress.title.or_else(|| old.title.clone());
                progress.video_title = progress.video_title.or_else(|| old.video_title.clone());
                progress.poster = progress.poster.or_else(|| old.poster.clone());
                progress.updated_at = progress.updated_at.or(old.updated_at);
            }
            inner.progress.insert(progress.video.clone(), progress);
        }
        StoreOp::SetWatched { video, watched } => {
            inner
                .progress
                .entry(video.clone())
                .or_insert_with(|| Progress::new(video))
                .watched = watched;
        }
        StoreOp::RememberStream(memory) => {
            inner.memory.push(memory);
            let extra = inner.memory.len().saturating_sub(MEMORY_LIMIT);
            inner.memory.drain(..extra);
        }
        StoreOp::SetPreferences(preferences) => inner.preferences = Some(preferences),
        StoreOp::LibraryAdd(item) => {
            inner.library.retain(|i| i.media != item.media);
            inner.library.insert(0, item);
        }
        StoreOp::LibraryRemove(media) => inner.library.retain(|i| i.media != media),
        _ => {}
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn load_snapshot(&self) -> Result<StoreSnapshot, StoreError> {
        let inner = self.lock()?;
        let mut providers: Vec<StoredProvider> = inner.providers.values().cloned().collect();
        providers.sort_by_key(|p| (p.position, p.descriptor.id.clone()));
        Ok(StoreSnapshot {
            providers,
            progress: inner.progress.values().cloned().collect(),
            memory: inner.memory.clone(),
            preferences: inner.preferences.clone(),
            library: inner.library.clone(),
        })
    }

    async fn apply(&self, op: StoreOp) -> Result<(), StoreError> {
        let mut inner = self.lock()?;
        apply(&mut inner, op);
        Ok(())
    }
}
