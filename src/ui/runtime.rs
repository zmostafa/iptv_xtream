//! Background work for the UI: futures run on a tokio runtime and their results come back to
//! the Slint event loop thread, where UI state (not `Send`) lives.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

type Callback = Box<dyn FnOnce(Box<dyn Any>)>;

thread_local! {
    static PENDING: RefCell<HashMap<u64, Callback>> = RefCell::new(HashMap::new());
}

pub fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("xtream-worker")
            .enable_all()
            .build()
            .expect("Failed to start the async runtime")
    })
}

/// Runs `task` in the background, then `done` with its output on the UI thread.
pub fn spawn<T: Send + 'static>(task: impl Future<Output = T> + Send + 'static, done: impl FnOnce(T) + 'static) {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let callback: Callback = Box::new(move |value| {
        if let Ok(value) = value.downcast::<T>() {
            done(*value);
        }
    });
    PENDING.with(|p| p.borrow_mut().insert(id, callback));
    runtime().spawn(async move {
        let value = task.await;
        let _ = slint::invoke_from_event_loop(move || {
            let callback = PENDING.with(|p| p.borrow_mut().remove(&id));
            if let Some(callback) = callback {
                callback(Box::new(value));
            }
        });
    });
}

/// Runs blocking work (database scans, decoding) off the UI thread.
pub fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    spawn(
        async move { tokio::task::spawn_blocking(work).await.expect("background task panicked") },
        done,
    );
}
