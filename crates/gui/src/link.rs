use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::Duration;

use blikk_core::client::{Answer, Client, Listener};
use blikk_core::paths::Paths;
use blikk_core::protocol::{Event, Request};
use rune::{AppHandle, Tx};

use crate::state::State;

const RETRY_AFTER: Duration = Duration::from_secs(1);

pub(crate) struct Link {
    handle: AppHandle<State>,
    client: Option<Arc<Client>>,
}

impl Link {
    pub(crate) const fn new(handle: AppHandle<State>) -> Self {
        Self {
            handle,
            client: None,
        }
    }

    pub(crate) fn send(
        &self,
        request: Request,
        on_answer: impl FnOnce(&mut State, Answer, &mut Tx) + Send + 'static,
    ) {
        let handle = self.handle.clone();
        let forward = move |answer| {
            handle.update(move |state, tx| on_answer(state, answer, tx));
        };
        match &self.client {
            Some(client) => client.send(request, forward),
            None => forward(Err("The Blikk service is not running".to_owned())),
        }
    }

    pub(crate) fn later(&self, act: impl FnOnce(&mut State, &mut Tx) + Send + 'static) {
        self.handle.update(act);
    }

    pub(crate) fn connected(&mut self, client: Arc<Client>) {
        self.client = Some(client);
    }

    pub(crate) fn lost(&mut self) {
        self.client = None;
    }
}

pub(crate) struct Forward {
    handle: AppHandle<State>,
    lost: Sender<()>,
}

impl Forward {
    pub(crate) const fn new(handle: AppHandle<State>, lost: Sender<()>) -> Self {
        Self { handle, lost }
    }
}

impl Listener for Forward {
    fn on_event(&mut self, event: Event) {
        self.handle
            .update(move |state, tx| state.receive(event, tx));
    }

    fn on_lost(&mut self) {
        self.lost.send(()).unwrap_or_default();
    }
}

pub(crate) fn follow(paths: Paths, service: PathBuf, handle: AppHandle<State>) {
    thread::spawn(move || {
        loop {
            let (lost, is_lost) = channel();
            let listener = Forward::new(handle.clone(), lost);
            match Client::connect_or_start(&paths, &service, listener) {
                Ok(client) => {
                    let client = Arc::new(client);
                    handle.update(move |state, _| state.link.connected(client));
                    is_lost.recv().unwrap_or_default();
                    handle.update(|state, _| state.link.lost());
                }
                Err(error) => {
                    let message = format!("The Blikk service did not start: {error}");
                    handle.update(move |state, tx| state.toast(message, tx));
                }
            }
            thread::sleep(RETRY_AFTER);
        }
    });
}
