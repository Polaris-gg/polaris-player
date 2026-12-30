//! Foreground/background task helpers for the core.
//!
//! The player keeps the same shape it had on GTK: a plain `Rc<Player>` whose
//! network work runs on the tokio runtime and whose completion runs back on
//! the UI thread. GTK used `glib::spawn_future_local` and
//! `glib::timeout_add_local_once`; GPUI's foreground executor is a
//! non-`Send` local executor that polls tasks on the main thread, which is
//! exactly what those glib calls did.
//!
//! `init` installs clones of the application's executors in thread-local
//! storage once the GPUI application starts, so existing call sites only need
//! `tasks::spawn(...)`, `tasks::spawn_after(...)` and `tasks::spawn_idle(...)`.

use std::cell::RefCell;
use std::future::Future;
use std::time::Duration;

use gpui_kit::{BackgroundExecutor, ForegroundExecutor};

thread_local! {
    static FOREGROUND: RefCell<Option<ForegroundExecutor>> = RefCell::new(None);
    static BACKGROUND: RefCell<Option<BackgroundExecutor>> = RefCell::new(None);
}

/// Install the GPUI executors. Call once right after the application starts,
/// before any player or service task is spawned.
pub fn init(cx: &mut gpui_kit::App) {
    FOREGROUND.with(|slot| *slot.borrow_mut() = Some(cx.foreground_executor().clone()));
    BACKGROUND.with(|slot| *slot.borrow_mut() = Some(cx.background_executor().clone()));
}

/// Spawn a future on the UI thread's foreground executor. Fire-and-forget.
pub fn spawn<F>(future: F)
where
    F: Future<Output = ()> + 'static,
{
    FOREGROUND.with(|slot| {
        if let Some(executor) = slot.borrow().clone() {
            executor.spawn(future).detach();
        } else {
            tracing::warn!("tasks::spawn called before tasks::init; future dropped");
        }
    });
}

/// Run a closure on the UI thread after `duration`.
pub fn spawn_after<F>(duration: Duration, f: F)
where
    F: FnOnce() + 'static,
{
    let timer = BACKGROUND.with(|slot| slot.borrow().clone().map(|executor| executor.timer(duration)));
    match timer {
        Some(timer) => spawn(async move {
            timer.await;
            f();
        }),
        None => tracing::warn!("tasks::spawn_after called before tasks::init; timer dropped"),
    }
}

/// Run a closure on the next UI turn.
pub fn spawn_idle<F>(f: F)
where
    F: FnOnce() + 'static,
{
    spawn(async move { f() });
}

/// Await a tokio `JoinHandle` and run `done` on the main thread.
pub fn on_join<T, F>(handle: tokio::task::JoinHandle<T>, done: F)
where
    T: 'static,
    F: FnOnce(Result<T, tokio::task::JoinError>) + 'static,
{
    spawn(async move {
        done(handle.await);
    });
}

/// Whether the executors have been installed.
pub fn is_ready() -> bool {
    FOREGROUND.with(|slot| slot.borrow().is_some())
}
