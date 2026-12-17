use std::any::Any;
use std::future::poll_fn;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Poll, Waker};

enum Finished<T> {
    Done(T),
    Panicked(Box<dyn Any + Send + 'static>),
}

struct Shared<T> {
    finished: Option<Finished<T>>,
    waker: Option<Waker>,
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A real thread, not the background executor: a test's executor runs
/// background work on the thread driving the window, so an answer that is held
/// would hold the whole test.
pub(crate) async fn on_a_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, std::io::Error> {
    let builder = std::thread::Builder::new().name("proofread-forge-request".to_owned());
    on_a_thread_with(builder, work).await
}

async fn on_a_thread_with<T: Send + 'static>(
    builder: std::thread::Builder,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, std::io::Error> {
    let shared = Arc::new(Mutex::new(Shared {
        finished: None,
        waker: None,
    }));
    let worker = Arc::clone(&shared);
    builder.spawn(move || {
        let finished = match catch_unwind(AssertUnwindSafe(work)) {
            Ok(value) => Finished::Done(value),
            Err(panicked) => Finished::Panicked(panicked),
        };
        let waker = {
            let mut shared = lock(&worker);
            shared.finished = Some(finished);
            shared.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    })?;
    let value = poll_fn(|context| {
        let mut shared = lock(&shared);
        match shared.finished.take() {
            Some(Finished::Done(value)) => Poll::Ready(value),
            Some(Finished::Panicked(panicked)) => resume_unwind(panicked),
            None => {
                shared.waker = Some(context.waker().clone());
                Poll::Pending
            }
        }
    })
    .await;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Wake};

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        struct ThreadWaker(std::thread::Thread);
        impl Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = pin!(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(value) => return value,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    #[test]
    fn a_result_is_brought_back_across_the_threads() {
        assert_eq!(block_on(on_a_thread(|| 6 * 7)).unwrap(), 42);
    }

    #[test]
    fn a_thread_that_cannot_start_is_an_error_and_runs_nothing() {
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let touched = Arc::clone(&ran);
        let outcome = block_on(on_a_thread_with(
            std::thread::Builder::new().stack_size(usize::MAX),
            move || {
                touched.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        ));
        assert!(outcome.is_err(), "the thread could not be started");
        assert!(
            !ran.load(std::sync::atomic::Ordering::SeqCst),
            "the work did not run"
        );
    }

    #[test]
    fn a_panic_on_the_thread_is_raised_again_in_the_waiting_task() {
        let panicked = catch_unwind(|| block_on(on_a_thread(|| panic!("the request panicked"))));
        assert!(panicked.is_err(), "the panic is not swallowed");
    }
}
