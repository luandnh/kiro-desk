//! Per-session in-memory ring-buffered event log with monotonic sequence numbers,
//! cursor replay, resync gap detection, and live broadcast fan-out.

use std::collections::VecDeque;
use std::sync::Mutex;

use chrono::Utc;
use tokio::sync::broadcast;

use crate::protocol::{KiroDeskEvent, KiroDeskEventPayload};

/// Default ring buffer capacity (matches `EVENT_BUFFER_SIZE` in `EventStore.ts`).
pub const EVENT_BUFFER_SIZE: usize = 5000;

/// Broadcast channel buffer size for live WebSocket fan-out.
const BROADCAST_CAPACITY: usize = 1024;

/// Result of replaying events after a client cursor.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayBatch {
    pub events: Vec<KiroDeskEvent>,
    /// True when the client's cursor predates the buffer tail (or exceeds the head after a
    /// server restart), meaning the client must resync by refetching the full transcript.
    pub gap: bool,
}

struct Inner {
    buffer: VecDeque<KiroDeskEvent>,
    seq: u64,
}

/// Bounded in-memory event log for a single chat session.
pub struct EventStore {
    chat_id: String,
    capacity: usize,
    inner: Mutex<Inner>,
    tx: broadcast::Sender<KiroDeskEvent>,
}

impl EventStore {
    pub fn new(chat_id: impl Into<String>) -> Self {
        Self::with_capacity(chat_id, EVENT_BUFFER_SIZE)
    }

    pub fn with_capacity(chat_id: impl Into<String>, capacity: usize) -> Self {
        let cap = capacity.max(1);
        let (tx, _rx) = broadcast::channel(BROADCAST_CAPACITY);
        Self {
            chat_id: chat_id.into(),
            capacity: cap,
            inner: Mutex::new(Inner {
                buffer: VecDeque::with_capacity(cap.min(256)),
                seq: 0,
            }),
            tx,
        }
    }

    pub fn chat_id(&self) -> &str {
        &self.chat_id
    }

    /// Appends an event with the next strictly increasing `seq` (starting at 1),
    /// evicts the oldest entry if over capacity, and fans it out to live subscribers.
    pub fn append(&self, payload: KiroDeskEventPayload) -> KiroDeskEvent {
        let event = {
            let mut inner = self.inner.lock().expect("event store mutex poisoned");
            inner.seq += 1;
            let event = KiroDeskEvent {
                seq: inner.seq,
                ts: Utc::now().timestamp_millis(),
                chat_id: self.chat_id.clone(),
                payload,
            };
            inner.buffer.push_back(event.clone());
            if inner.buffer.len() > self.capacity {
                inner.buffer.pop_front();
            }
            event
        };
        let _ = self.tx.send(event.clone());
        event
    }

    /// Highest assigned `seq` (`0` before any event has been recorded).
    pub fn head(&self) -> u64 {
        self.inner.lock().expect("event store mutex poisoned").seq
    }

    /// Oldest `seq` currently retained in the ring buffer (`0` when empty).
    pub fn tail(&self) -> u64 {
        self.inner
            .lock()
            .expect("event store mutex poisoned")
            .buffer
            .front()
            .map_or(0, |e| e.seq)
    }

    /// Returns all buffered events with `seq > cursor` and whether a gap occurred.
    pub fn get_since(&self, cursor: u64) -> ReplayBatch {
        let inner = self.inner.lock().expect("event store mutex poisoned");
        compute_since(&inner, cursor)
    }

    /// Subscribes to future live events.
    pub fn subscribe(&self) -> broadcast::Receiver<KiroDeskEvent> {
        self.tx.subscribe()
    }

    /// Atomically subscribes to live events and computes the replay batch for `cursor`
    /// so no event can be missed in the window between replay and live streaming.
    pub fn subscribe_with_replay(
        &self,
        cursor: u64,
    ) -> (ReplayBatch, broadcast::Receiver<KiroDeskEvent>) {
        let inner = self.inner.lock().expect("event store mutex poisoned");
        let rx = self.tx.subscribe();
        let batch = compute_since(&inner, cursor);
        (batch, rx)
    }
}

fn compute_since(inner: &Inner, cursor: u64) -> ReplayBatch {
    if inner.buffer.is_empty() {
        return ReplayBatch {
            events: Vec::new(),
            gap: cursor > 0,
        };
    }
    let tail = inner.buffer.front().expect("non-empty buffer").seq;
    let head = inner.seq;
    let gap = (cursor > 0 && cursor < tail.saturating_sub(1)) || cursor > head;
    let events = if gap {
        Vec::new()
    } else {
        inner
            .buffer
            .iter()
            .filter(|e| e.seq > cursor)
            .cloned()
            .collect()
    };
    ReplayBatch { events, gap }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title_event(t: &str) -> KiroDeskEventPayload {
        KiroDeskEventPayload::TitleChanged {
            title: t.to_string(),
        }
    }

    #[test]
    fn monotonic_seq_replay_and_ring_wrap_resync() {
        let store = EventStore::with_capacity("chat-1", 3);
        assert_eq!(store.head(), 0);
        assert_eq!(store.tail(), 0);

        // Empty store: cursor 0 has no gap, cursor > 0 signals resync (e.g. after restart).
        assert!(!store.get_since(0).gap);
        assert!(store.get_since(5).gap);

        let e1 = store.append(title_event("one"));
        let e2 = store.append(title_event("two"));
        let e3 = store.append(title_event("three"));
        assert_eq!((e1.seq, e2.seq, e3.seq), (1, 2, 3));
        assert_eq!(store.tail(), 1);
        assert_eq!(store.head(), 3);

        // Replay from cursor 1 returns [2, 3] without gap.
        let r = store.get_since(1);
        assert!(!r.gap);
        assert_eq!(
            r.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![2, 3]
        );

        // Push 4 and 5: ring wraps to [3, 4, 5], tail = 3.
        store.append(title_event("four"));
        store.append(title_event("five"));
        assert_eq!(store.tail(), 3);
        assert_eq!(store.head(), 5);

        // Cursor 2 is right before tail (3): no events lost between 2 and 3.
        let r2 = store.get_since(2);
        assert!(!r2.gap);
        assert_eq!(
            r2.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );

        // Cursor 1 missed event 2 -> gap/resync required.
        let r1 = store.get_since(1);
        assert!(r1.gap);
        assert!(r1.events.is_empty());

        // Cursor > head (stale client after restart) -> gap/resync required.
        assert!(store.get_since(99).gap);

        // Cursor == head -> caught up, no gap, no events.
        let r5 = store.get_since(5);
        assert!(!r5.gap);
        assert!(r5.events.is_empty());
    }

    #[tokio::test]
    async fn live_subscriber_receives_appended_events() {
        let store = EventStore::with_capacity("chat-live", 10);
        store.append(title_event("before"));

        let (replay, mut rx) = store.subscribe_with_replay(0);
        assert_eq!(replay.events.len(), 1);
        assert_eq!(replay.events[0].seq, 1);

        store.append(title_event("after"));
        let live = rx.recv().await.unwrap();
        assert_eq!(live.seq, 2);
        assert_eq!(live.chat_id, "chat-live");
    }
}
