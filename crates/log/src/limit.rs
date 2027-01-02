use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tracing::callsite::Identifier;
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

const MOST: u32 = 200;
const PERIOD: Duration = Duration::from_hours(1);

#[derive(Default)]
pub(crate) struct Limit(Mutex<HashMap<Identifier, (Instant, u32)>>);

impl Limit {
    fn count(&self, kind: Identifier) -> u32 {
        let mut counts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (since, count) = counts.entry(kind).or_insert_with(|| (Instant::now(), 0));
        if since.elapsed() >= PERIOD {
            (*since, *count) = (Instant::now(), 0);
        }
        *count = count.saturating_add(1);
        *count
    }
}

impl<S: Subscriber> Layer<S> for Limit {
    fn event_enabled(&self, event: &Event<'_>, _: Context<'_, S>) -> bool {
        let kind = event.metadata();
        let count = self.count(kind.callsite());
        if count == MOST {
            tracing::warn!(
                "{}:{} repeats too often, the rest of this hour is left out",
                kind.target(),
                kind.line().unwrap_or_default()
            );
        }
        count <= MOST
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read};

    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    #[test]
    fn a_line_that_repeats_is_left_out_and_others_stay() {
        let (mut lines, log) = io::pipe().unwrap();
        let log = tracing_subscriber::fmt()
            .with_writer(Mutex::new(log))
            .finish()
            .with(Limit::default());
        tracing::subscriber::with_default(log, || {
            for number in 0..1000 {
                tracing::info!("broken photo {number}");
            }
            tracing::info!("the end");
        });

        let mut told = String::new();
        lines.read_to_string(&mut told).unwrap();
        assert_eq!(told.matches("broken photo").count(), 200);
        assert!(told.contains("the end"));
    }
}
