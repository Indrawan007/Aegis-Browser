//! Promise jobs and rejected promises.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{self, Poll, Wake, Waker};

use boa_engine::builtins::promise::{OperationType, Promise, PromiseState};
use boa_engine::context::HostHooks;
use boa_engine::job::{Job, JobExecutor, NativeAsyncJob};
use boa_engine::object::builtins::JsPromise;
use boa_engine::{Context, JsError, JsObject, JsResult};

/// Jobs that one call to [`JobExecutor::run_jobs`] runs at most. A script can
/// keep the queue filled forever.
const MAX_JOBS: usize = 1_000_000;
const MAX_ERRORS: usize = 256;
/// Largest `ArrayBuffer`, in bytes.
const MAX_BUFFER_SIZE: u64 = 256 * 1024 * 1024;

/// Errors that no script handled.
#[derive(Default)]
pub(crate) struct UncaughtErrors {
    errors: RefCell<Vec<String>>,
    rejected: RefCell<Vec<JsObject<Promise>>>,
}

impl UncaughtErrors {
    pub(crate) fn push(&self, message: String) {
        let mut errors = self.errors.borrow_mut();
        if errors.len() < MAX_ERRORS {
            errors.push(message);
        }
    }

    pub(crate) fn take(&self) -> Vec<String> {
        self.errors.take()
    }

    /// Promises that still have no handler when all jobs are done never get one
    /// in time.
    pub(crate) fn collect_rejected(&self) {
        for promise in self.rejected.take() {
            if let PromiseState::Rejected(reason) = JsPromise::from(promise).state() {
                let error = crate::runtime::describe(&JsError::from_opaque(reason));
                self.push(format!("uncaught (in promise): {error}"));
            }
        }
    }
}

/// Whether an asynchronous job wants to go on.
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Runs jobs until none is left. Unlike Boa's own executor it never waits: a
/// job that is not ready when the queue is empty is dropped.
#[derive(Default)]
pub(crate) struct JobQueue {
    jobs: RefCell<VecDeque<Job>>,
    async_jobs: RefCell<Vec<NativeAsyncJob>>,
    uncaught: Rc<UncaughtErrors>,
}

impl JobQueue {
    pub(crate) fn new(uncaught: Rc<UncaughtErrors>) -> Self {
        Self {
            uncaught,
            ..Self::default()
        }
    }

    fn record<T>(&self, result: JsResult<T>) {
        if let Err(error) = result {
            self.uncaught.push(crate::runtime::describe(&error));
        }
    }
}

impl JobExecutor for JobQueue {
    fn enqueue_job(self: Rc<Self>, job: Job, _context: &mut Context) {
        match job {
            Job::AsyncJob(job) => self.async_jobs.borrow_mut().push(job),
            Job::PromiseJob(_) | Job::GenericJob(_) => self.jobs.borrow_mut().push_back(job),
            // Timers belong to the host, and finalizers are optional.
            _ => {}
        }
    }

    fn run_jobs(self: Rc<Self>, context: &mut Context) -> JsResult<()> {
        let context = RefCell::new(context);
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(Arc::clone(&woken));
        let mut poll_context = task::Context::from_waker(&waker);
        let mut waiting = Vec::new();
        let mut left = MAX_JOBS;
        loop {
            let started = self.async_jobs.take();
            waiting.extend(started.into_iter().map(|job| Box::pin(job.call(&context))));
            let mut progress = false;
            woken.0.store(false, Ordering::Relaxed);
            waiting.retain_mut(|job| match job.as_mut().poll(&mut poll_context) {
                Poll::Ready(result) => {
                    self.record(result);
                    progress = true;
                    false
                }
                Poll::Pending => true,
            });
            progress |= woken.0.load(Ordering::Relaxed);

            let job = self.jobs.borrow_mut().pop_front();
            let context = &mut context.borrow_mut();
            match job {
                Some(_) if left == 0 => {
                    self.jobs.borrow_mut().clear();
                    self.uncaught
                        .push(format!("more than {MAX_JOBS} promise jobs"));
                    break;
                }
                Some(Job::PromiseJob(job)) => self.record(job.call(context)),
                Some(Job::GenericJob(job)) => self.record(job.call(context)),
                Some(_) => {}
                None if progress || !self.async_jobs.borrow().is_empty() => {}
                None => break,
            }
            left = left.saturating_sub(1);
        }
        context.borrow_mut().clear_kept_objects();
        Ok(())
    }
}

/// How the engine reaches its host.
pub(crate) struct Hooks {
    pub(crate) uncaught: Rc<UncaughtErrors>,
}

impl HostHooks for Hooks {
    fn promise_rejection_tracker(
        &self,
        promise: &JsObject<Promise>,
        operation: OperationType,
        _context: &mut Context,
    ) {
        let mut rejected = self.uncaught.rejected.borrow_mut();
        match operation {
            OperationType::Reject => rejected.push(promise.clone()),
            OperationType::Handle => rejected.retain(|other| other != promise),
        }
    }

    /// Everybody is in the same time zone, so that it does not tell users apart.
    fn local_timezone_offset_seconds(&self, _unix_time_seconds: i64) -> i32 {
        0
    }

    fn max_buffer_size(&self, _context: &mut Context) -> u64 {
        MAX_BUFFER_SIZE
    }
}
