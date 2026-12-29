use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::source::{Source, SourceError, Value};

const READ_AGAIN_AFTER: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub secret_uid: String,
    pub secret_generation: u64,
    pub source: String,
    pub item: String,
    pub field: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    StillReading,
    Source(SourceError),
}

enum State {
    Reading { before: Option<SourceError> },
    Held(Value),
    Failed(SourceError, Instant),
}

struct Slot {
    grant: String,
    wanted: Wanted,
    read: u64,
    state: State,
}

pub struct Held {
    sources: Vec<Box<dyn Source>>,
    slots: Mutex<Slots>,
    changed: Condvar,
}

#[derive(Default)]
struct Slots {
    by_grant_uid: HashMap<String, Slot>,
    reads: u64,
}

impl Held {
    pub fn new(sources: Vec<Box<dyn Source>>) -> Arc<Held> {
        Arc::new(Held {
            sources,
            slots: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    pub fn sources(&self) -> &[Box<dyn Source>] {
        &self.sources
    }

    pub fn source(&self, name: &str) -> Result<&dyn Source, String> {
        self.sources
            .iter()
            .find(|s| s.name() == name)
            .map(AsRef::as_ref)
            .ok_or_else(|| {
                let known: Vec<_> = self.sources.iter().map(|s| s.name()).collect();
                format!(
                    "the broker has no source {name}; it has {}",
                    known.join(", ")
                )
            })
    }

    pub fn value(
        self: &Arc<Self>,
        (grant, grant_uid): (&str, &str),
        wanted: &Wanted,
        patience: Duration,
    ) -> Result<Value, Missing> {
        let deadline = Instant::now() + patience;
        let mut slots = self.lock();
        loop {
            let slot = slots.by_grant_uid.get(grant_uid);
            let before = match slot.filter(|s| s.wanted == *wanted).map(|s| &s.state) {
                Some(State::Held(value)) => return Ok(value.clone()),
                Some(State::Reading { before }) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(before
                            .clone()
                            .map_or(Missing::StillReading, Missing::Source));
                    }
                    slots = self
                        .changed
                        .wait_timeout(slots, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                    continue;
                }
                Some(State::Failed(why, at)) if at.elapsed() < READ_AGAIN_AFTER => {
                    return Err(Missing::Source(why.clone()));
                }
                Some(State::Failed(why, _)) => Some(why.clone()),
                None => None,
            };
            slots.reads += 1;
            let read = slots.reads;
            let slot = Slot {
                grant: grant.into(),
                wanted: wanted.clone(),
                read,
                state: State::Reading { before },
            };
            slots.by_grant_uid.insert(grant_uid.into(), slot);
            self.start_reading(grant_uid.into(), wanted.clone(), read);
        }
    }

    fn start_reading(self: &Arc<Self>, grant_uid: String, wanted: Wanted, read: u64) {
        let held = self.clone();
        std::thread::spawn(move || {
            let answer = match held.source(&wanted.source) {
                Ok(source) => source.read(&wanted.item, wanted.field.as_deref()),
                Err(why) => Err(SourceError::Setup(why)),
            };
            let mut slots = held.lock();
            if let Some(slot) = slots.by_grant_uid.get_mut(&grant_uid)
                && slot.read == read
            {
                slot.state = match answer {
                    Ok(value) => State::Held(value),
                    Err(why) => State::Failed(why, Instant::now()),
                };
            }
            held.changed.notify_all();
        });
    }

    pub fn forget_item(&self, source: &str, item: &str) {
        self.lock()
            .by_grant_uid
            .retain(|_, s| s.wanted.source != source || s.wanted.item != item);
        self.changed.notify_all();
    }

    pub fn forget_ended(&self, still_in_use: impl Fn(&str, &str) -> bool) {
        let known: Vec<(String, String)> = self
            .lock()
            .by_grant_uid
            .iter()
            .map(|(uid, slot)| (slot.grant.clone(), uid.clone()))
            .collect();
        for (grant, uid) in known {
            if !still_in_use(&grant, &uid) {
                self.lock().by_grant_uid.remove(&uid);
            }
        }
        self.changed.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::SourceState;
    use std::sync::atomic::{AtomicU32, Ordering};
    use zeroize::Zeroizing;

    struct Slow(Arc<AtomicU32>);

    impl Source for Slow {
        fn name(&self) -> &'static str {
            "slow"
        }
        fn state(&self) -> (SourceState, Option<String>) {
            (SourceState::Ready, None)
        }
        fn read(&self, _: &str, _: Option<&str>) -> Result<Value, SourceError> {
            let nth = self.0.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(200));
            Ok(Value::new(Zeroizing::new(format!("made-up-value-{nth}"))).unwrap())
        }
        fn save(&self, _: &str, _: &str, _: &Value) -> Result<(), SourceError> {
            Ok(())
        }
        fn unlock(&self) -> Result<(), SourceError> {
            Ok(())
        }
    }

    fn wanted() -> Wanted {
        Wanted {
            secret_uid: "s".into(),
            secret_generation: 1,
            source: "slow".into(),
            item: "a/b".into(),
            field: None,
        }
    }

    #[test]
    fn a_slow_source_is_read_once_and_never_blocks_past_the_patience() {
        let reads = Arc::new(AtomicU32::new(0));
        let held = Held::new(vec![Box::new(Slow(reads.clone()))]);
        let quick = held.value(("g", "u"), &wanted(), Duration::from_millis(10));
        assert_eq!(quick.unwrap_err(), Missing::StillReading);
        let patient = held.value(("g", "u"), &wanted(), Duration::from_secs(10));
        assert_eq!(patient.unwrap().expose(), "made-up-value-0");
        held.value(("g", "u"), &wanted(), Duration::ZERO).unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_read_that_started_before_a_new_value_was_saved_is_thrown_away() {
        let reads = Arc::new(AtomicU32::new(0));
        let held = Held::new(vec![Box::new(Slow(reads))]);
        let _ = held.value(("g", "u"), &wanted(), Duration::from_millis(10));
        held.forget_item("slow", "a/b");
        let value = held.value(("g", "u"), &wanted(), Duration::from_secs(10));
        assert_eq!(value.unwrap().expose(), "made-up-value-1");
    }

    #[test]
    fn a_value_goes_with_its_grant() {
        let held = Held::new(vec![Box::new(Slow(Arc::default()))]);
        held.value(("g", "u"), &wanted(), Duration::from_secs(10))
            .unwrap();
        held.forget_ended(|_, _| true);
        assert_eq!(held.lock().by_grant_uid.len(), 1);
        held.forget_ended(|_, _| false);
        assert!(held.lock().by_grant_uid.is_empty());
    }
}
