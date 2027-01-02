use std::sync::Arc;
use std::thread;
use std::time::Duration;

use blikk_import::phone;

use crate::hub::Hub;

const RETRY: Duration = Duration::from_secs(30);

pub(crate) fn watch(hub: &Arc<Hub>) {
    let hub = Arc::clone(hub);
    thread::spawn(move || {
        loop {
            let Err(error) = phone::watch(&mut |phones| hub.set_phones(phones));
            hub.set_phones(&[]);
            tracing::warn!("phones were not followed for a moment: {error}");
            thread::sleep(RETRY);
        }
    });
}
