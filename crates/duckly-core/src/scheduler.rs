//! Per-provider concurrency limit with a FIFO queue.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use duckly_model::{ProviderId, RequestId};
use duckly_ports::ProviderRequest;

use crate::Effect;

/// A request waiting for a free slot at its provider.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// Id the response will carry.
    pub req: RequestId,
    /// Whom to ask.
    pub provider: ProviderId,
    /// What to ask.
    pub request: ProviderRequest,
    /// Counted from the moment the job starts, not from when it was queued.
    pub timeout: Duration,
}

#[derive(Debug, Clone, Default)]
struct Slot {
    running: BTreeSet<RequestId>,
    queue: VecDeque<Job>,
}

/// Keeps at most `max` requests running per provider; the rest wait in order.
#[derive(Debug, Clone, Default)]
pub struct Scheduler {
    slots: BTreeMap<ProviderId, Slot>,
}

fn start(slot: &mut Slot, job: Job, effects: &mut Vec<Effect>) {
    slot.running.insert(job.req);
    effects.push(Effect::Fetch {
        req: job.req,
        provider: job.provider,
        request: job.request,
        timeout: job.timeout,
    });
}

impl Scheduler {
    /// Starts the job now if the provider has a free slot, otherwise queues it.
    pub fn enqueue(&mut self, job: Job, max: usize, effects: &mut Vec<Effect>) {
        let slot = self.slots.entry(job.provider.clone()).or_default();
        if slot.running.len() < max {
            start(slot, job, effects);
        } else {
            slot.queue.push_back(job);
        }
    }

    /// A running request ended (answered or cancelled): free its slot and start the next job.
    pub fn finish(
        &mut self,
        provider: &ProviderId,
        req: RequestId,
        max: usize,
        effects: &mut Vec<Effect>,
    ) {
        let Some(slot) = self.slots.get_mut(provider) else {
            return;
        };
        slot.running.remove(&req);
        while slot.running.len() < max {
            let Some(job) = slot.queue.pop_front() else {
                break;
            };
            start(slot, job, effects);
        }
    }

    /// Removes a job that has not started yet. Returns `true` if it was found.
    pub fn drop_queued(&mut self, provider: &ProviderId, req: RequestId) -> bool {
        let Some(slot) = self.slots.get_mut(provider) else {
            return false;
        };
        let before = slot.queue.len();
        slot.queue.retain(|job| job.req != req);
        slot.queue.len() != before
    }

    /// How many requests run and wait, per provider.
    pub fn load(&self) -> impl Iterator<Item = (&ProviderId, usize, usize)> {
        self.slots
            .iter()
            .map(|(provider, slot)| (provider, slot.running.len(), slot.queue.len()))
    }
}
