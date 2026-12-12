use fleet_api::board;
use fleet_api::event::{Event, Page, Source};
use fleet_api::{Object, Observation, Store, StoreError};

const PAGE: usize = 1_000;

pub(crate) fn own_events(store: &dyn Store, task: &Object) -> Result<Vec<Event>, StoreError> {
    let boards = match store.list(board::KIND) {
        Observation::Known(boards) => boards,
        Observation::Unknown { why } => return Err(StoreError::Unknown(why)),
    };
    let mut own = Vec::new();
    for b in boards {
        let mut after = 0;
        loop {
            let events = match store.read_events(&b.metadata.name, after, PAGE)? {
                Page::Events(events) => events,
                Page::Expired { oldest } => {
                    after = oldest.saturating_sub(1);
                    continue;
                }
            };
            let Some(last) = events.last() else { break };
            after = last.seq;
            own.extend(events.into_iter().filter(|e| published_by(e, task)));
        }
    }
    Ok(own)
}

fn published_by(event: &Event, task: &Object) -> bool {
    matches!(&event.source, Source::Task(s)
        if s.task == task.metadata.name && s.uid == task.metadata.uid)
}
