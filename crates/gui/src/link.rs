use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use blikk_core::client::{Answer, Client, Listener};
use blikk_core::paths::Paths;
use blikk_core::problem::Problem;
use blikk_core::protocol::{Event, Request};
use blikk_log::Repeated;
use rune::{AppHandle, Tx};

use crate::problems::words;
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
            None => forward(Err(Problem::NoService)),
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
    connected: Option<Receiver<()>>,
    lost: Sender<()>,
}

impl Forward {
    pub(crate) const fn new(
        handle: AppHandle<State>,
        connected: Receiver<()>,
        lost: Sender<()>,
    ) -> Self {
        Self {
            handle,
            connected: Some(connected),
            lost,
        }
    }
}

impl Listener for Forward {
    fn on_event(&mut self, event: Event) {
        if let Some(connected) = self.connected.take() {
            connected.recv().unwrap_or_default();
        }
        self.handle
            .update(move |state, tx| state.receive(event, tx));
    }

    fn on_lost(&mut self) {
        self.lost.send(()).unwrap_or_default();
    }
}

pub(crate) fn follow(paths: Paths, service: PathBuf, handle: AppHandle<State>) {
    thread::spawn(move || {
        let mut failures = Repeated::default();
        loop {
            let (lost, is_lost) = channel();
            let (connected, is_connected) = channel();
            let listener = Forward::new(handle.clone(), is_connected, lost);
            match Client::connect_or_start(&paths, &service, listener) {
                Ok(client) => {
                    tracing::info!("connected to the service");
                    let client = Arc::new(client);
                    handle.update(move |state, _| state.link.connected(client));
                    connected.send(()).unwrap_or_default();
                    is_lost.recv().unwrap_or_default();
                    tracing::warn!("lost the service");
                    handle.update(|state, _| state.link.lost());
                }
                Err(error) => {
                    failures.warn(format!("could not reach the service: {error}"));
                    handle.update(|state, tx| state.toast(words(&Problem::NoService), tx));
                }
            }
            thread::sleep(RETRY_AFTER);
        }
    });
}
