//! Derived, never persisted. Admission order still comes from the durable
//! sequence. One final slot may serve bounded small work ahead of large files.
use super::*;
use std::collections::BTreeSet;

type Key = (u64, String);
const MAX_BYPASSES: usize = 128;
const SMALL: u64 = 1024 * 1024;

#[derive(Default)]
pub(in crate::transfers) struct Ready {
    all: BTreeSet<Key>,
    short: BTreeSet<Key>,
    bypasses: usize,
}

impl QueueState {
    pub(in crate::transfers) fn mark_ready(&mut self, id: &str) {
        let t = &self.tasks[id];
        let key = (t["seq"].as_u64().expect("queued sequence"), id.to_owned());
        if t["fileSize"]
            .as_u64()
            .is_some_and(|n| (1..=SMALL).contains(&n))
        {
            self.ready.short.insert(key.clone());
        }
        self.ready.all.insert(key);
    }

    pub(super) fn forget_ready(&mut self, id: &str) {
        let Some(seq) = self.tasks.get(id).and_then(|t| t["seq"].as_u64()) else {
            return;
        };
        let key = (seq, id.to_owned());
        self.ready.all.remove(&key);
        self.ready.short.remove(&key);
    }

    pub(super) fn rollback_ready(&mut self, seq: u64) {
        self.ready.all.retain(|(n, _)| *n <= seq);
        self.ready.short.retain(|(n, _)| *n <= seq);
    }

    pub(super) fn next_ready(&mut self, limit: usize) -> Option<String> {
        let paths: HashSet<_> = self
            .active
            .keys()
            .filter_map(|id| self.tasks.get(id)?["path"].as_str())
            .collect();
        let runnable = |(_, id): &&Key| {
            !self.tasks[id]["path"]
                .as_str()
                .is_some_and(|p| paths.contains(p))
        };
        let (_, head) = self.ready.all.iter().find(runnable)?;
        let prefer_short = self.active.len() + 1 == limit
            && self.ready.bypasses < MAX_BYPASSES
            && self.tasks[head]["fileSize"]
                .as_u64()
                .is_some_and(|n| n >= download::segments::MIN_MULTI_TOTAL);
        let pick = if prefer_short {
            self.ready
                .short
                .iter()
                .find(runnable)
                .map(|(_, id)| id)
                .unwrap_or(head)
        } else {
            head
        };
        self.ready.bypasses = if pick == head {
            0
        } else {
            self.ready.bypasses + 1
        };
        let id = pick.clone();
        self.forget_ready(&id);
        Some(id)
    }
}
