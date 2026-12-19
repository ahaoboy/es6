//! Local single-threaded executor for Rust futures exposed to JavaScript.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};

struct ReadyFlag(AtomicBool);

impl Wake for ReadyFlag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

pub(crate) enum TaskPoll {
    Ready,
    Pending,
    PendingWoken,
}

/// One spawned future owned by a realm. The `Arc<ReadyFlag>` implements the
/// standard waker, so pending futures can wake the executor from JS promise
/// reactions or other callbacks without a blocking thread.
pub(crate) struct Task {
    future: Pin<Box<dyn Future<Output = ()> + 'static>>,
    ready: Arc<ReadyFlag>,
}

impl Task {
    pub(crate) fn new(future: Pin<Box<dyn Future<Output = ()> + 'static>>) -> Self {
        Self {
            future,
            ready: Arc::new(ReadyFlag(AtomicBool::new(true))),
        }
    }

    #[inline]
    pub(crate) fn is_ready(&self) -> bool {
        self.ready.0.load(Ordering::Acquire)
    }

    pub(crate) fn poll(&mut self) -> TaskPoll {
        self.ready.0.store(false, Ordering::Release);
        let waker = Waker::from(self.ready.clone());
        let mut context = Context::from_waker(&waker);
        match self.future.as_mut().poll(&mut context) {
            Poll::Ready(()) => TaskPoll::Ready,
            Poll::Pending => {
                if self.ready.0.load(Ordering::Acquire) {
                    TaskPoll::PendingWoken
                } else {
                    TaskPoll::Pending
                }
            }
        }
    }
}
