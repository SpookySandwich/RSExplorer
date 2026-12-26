//! The one result of a thread that a window can wait a moment for, and a task as long as it takes.
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    task::{Context, Poll, Waker},
    time::Duration,
};

struct State<T> {
    value: Option<T>,
    /// Nothing more will come.
    over: bool,
    waker: Option<Waker>,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(super) struct Sender<T>(Arc<Shared<T>>);
pub(super) struct Receiver<T>(Arc<Shared<T>>);

pub(super) fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            value: None,
            over: false,
            waker: None,
        }),
        changed: Condvar::new(),
    });
    (Sender(shared.clone()), Receiver(shared))
}

impl<T> Sender<T> {
    pub(super) fn send(self, value: T) {
        self.0.lock().value = Some(value);
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.over = true;
        let waker = state.waker.take();
        drop(state);
        self.0.changed.notify_all();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Receiver<T> {
    /// Whether the thread is done, or is within that time.
    pub(super) fn wait(&self, patience: Duration) -> bool {
        let state = self.0.lock();
        let (state, _) = self
            .0
            .changed
            .wait_timeout_while(state, patience, |state| !state.over)
            .unwrap_or_else(|e| e.into_inner());
        state.over
    }

    pub(super) fn now(&self) -> Option<T> {
        self.0.lock().value.take()
    }
}

/// Nothing if the thread stopped without a result.
impl<T> Future for Receiver<T> {
    type Output = Option<T>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.0.lock();
        if state.over {
            return Poll::Ready(state.value.take());
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn a_result_is_waited_for_no_longer_than_allowed() {
        let (send, receive) = channel();
        assert!(!receive.wait(Duration::ZERO));
        let worker = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            send.send(7);
        });
        assert!(receive.wait(Duration::from_secs(5)));
        worker.join().unwrap();
        assert_eq!(pollster(receive), Some(7));
    }

    #[test]
    fn a_thread_that_stops_leaves_nobody_waiting() {
        let (send, receive) = channel::<u8>();
        let worker = thread::spawn(move || drop(send));
        assert_eq!(pollster(receive), None);
        worker.join().unwrap();
    }

    /// Runs a future on this thread, woken by the other.
    fn pollster<F: Future>(future: F) -> F::Output {
        struct Thread(thread::Thread);
        impl std::task::Wake for Thread {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Arc::new(Thread(thread::current())).into();
        let mut future = std::pin::pin!(future);
        loop {
            match future.as_mut().poll(&mut Context::from_waker(&waker)) {
                Poll::Ready(value) => return value,
                Poll::Pending => thread::park_timeout(Duration::from_secs(5)),
            }
        }
    }
}
