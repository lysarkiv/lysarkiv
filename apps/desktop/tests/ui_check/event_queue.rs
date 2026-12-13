//! Opt-in UI executor for the asynchronous picker check. Other checks
//! keep their existing platform without a global event-loop proxy.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use slint::platform::EventLoopProxy;

type Event = Box<dyn FnOnce() + Send>;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static QUEUE: Arc<Mutex<VecDeque<Event>>> = Arc::default();
}

pub(super) fn enable() {
    ENABLED.with(|enabled| enabled.set(true));
}

pub(super) fn proxy() -> Option<Box<dyn EventLoopProxy>> {
    ENABLED.with(|enabled| {
        enabled.get().then(|| {
            QUEUE.with(|queue| Box::new(Proxy(Arc::clone(queue))) as Box<dyn EventLoopProxy>)
        })
    })
}

pub(super) fn drain() {
    QUEUE.with(|queue| {
        loop {
            let event = queue.lock().expect("event queue").pop_front();
            let Some(event) = event else { break };
            event();
        }
    });
}

struct Proxy(Arc<Mutex<VecDeque<Event>>>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }

    fn invoke_from_event_loop(&self, event: Event) -> Result<(), slint::EventLoopError> {
        self.0.lock().expect("event queue").push_back(event);
        Ok(())
    }
}
