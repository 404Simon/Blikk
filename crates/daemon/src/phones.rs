use std::convert::Infallible;
use std::fmt::Display;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use blikk_import::phone::OnChange;
use blikk_import::{android, iphone};
use blikk_log::Repeated;

use crate::hub::Hub;

const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum System {
    Android,
    Ios,
}

pub(crate) fn watch(hub: &Arc<Hub>) {
    follow(hub, System::Android, android::watch);
    follow(hub, System::Ios, iphone::watch);
}

fn follow<E: Display + 'static>(
    hub: &Arc<Hub>,
    system: System,
    watch: fn(&mut OnChange) -> Result<Infallible, E>,
) {
    let hub = Arc::clone(hub);
    thread::spawn(move || {
        let mut failures = Repeated::default();
        loop {
            let Err(error) = watch(&mut |phones| hub.set_phones(system, phones));
            hub.set_phones(system, &[]);
            failures.warn(format!("{system:?} phones are not followed: {error}"));
            thread::sleep(RETRY);
        }
    });
}
