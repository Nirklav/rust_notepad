use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui;

use crate::error::AppError;

pub trait UiAction<A>: Send + 'static {
    fn run(self: Box<Self>, app: &mut A, ctx: &egui::Context);
}

impl<A, F> UiAction<A> for F
where
    F: FnOnce(&mut A, &egui::Context) + Send + 'static,
{
    fn run(self: Box<Self>, app: &mut A, ctx: &egui::Context) {
        (*self)(app, ctx);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum UiPriority {
    Normal,
    Low,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum UiKey {
    Static(&'static str),
    TaskProgress(u64),
}

struct PriorityLane<A> {
    fifo: VecDeque<Box<dyn UiAction<A>>>,
    coalesced_order: VecDeque<UiKey>,
    coalesced: HashMap<UiKey, Box<dyn UiAction<A>>>,
}

impl<A> Default for PriorityLane<A> {
    fn default() -> Self {
        Self {
            fifo: VecDeque::new(),
            coalesced_order: VecDeque::new(),
            coalesced: HashMap::new(),
        }
    }
}

impl<A> PriorityLane<A> {
    fn push(&mut self, action: Box<dyn UiAction<A>>) {
        self.fifo.push_back(action);
    }

    fn push_coalesced(&mut self, key: UiKey, action: Box<dyn UiAction<A>>) {
        if self.coalesced.insert(key, action).is_none() {
            self.coalesced_order.push_back(key);
        }
    }

    fn drain_into(&mut self, out: &mut Vec<Box<dyn UiAction<A>>>) {
        out.extend(self.fifo.drain(..));
        for key in self.coalesced_order.drain(..) {
            if let Some(action) = self.coalesced.remove(&key) {
                out.push(action);
            }
        }
    }

    fn clear(&mut self) {
        self.fifo.clear();
        self.coalesced_order.clear();
        self.coalesced.clear();
    }
}

struct UiQueueInner<A> {
    ctx: Option<egui::Context>,
    closed: bool,
    normal: PriorityLane<A>,
    low: PriorityLane<A>,
}

impl<A> Default for UiQueueInner<A> {
    fn default() -> Self {
        Self {
            ctx: None,
            closed: false,
            normal: PriorityLane::default(),
            low: PriorityLane::default(),
        }
    }
}

impl<A> UiQueueInner<A> {
    fn lane_mut(&mut self, priority: UiPriority) -> &mut PriorityLane<A> {
        match priority {
            UiPriority::Normal => &mut self.normal,
            UiPriority::Low => &mut self.low,
        }
    }
}

pub struct UiHandle<A> {
    inner: Arc<Mutex<UiQueueInner<A>>>,
}

impl<A> Clone for UiHandle<A> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<A: 'static> UiHandle<A> {
    pub fn attach(&self, ctx: egui::Context) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.ctx = Some(ctx.clone());
        }
        ctx.request_repaint();
    }

    pub fn post(&self, action: impl FnOnce(&mut A, &egui::Context) + Send + 'static) {
        self.post_with_priority(UiPriority::Normal, action);
    }

    pub fn post_with_priority(
        &self,
        priority: UiPriority,
        action: impl FnOnce(&mut A, &egui::Context) + Send + 'static,
    ) {
        self.post_action(priority, action);
    }

    pub fn post_action(&self, priority: UiPriority, action: impl UiAction<A>) {
        let wake_ctx = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };
            if inner.closed {
                return;
            }
            inner.lane_mut(priority).push(Box::new(action));
            inner.ctx.clone()
        };
        if let Some(ctx) = wake_ctx {
            ctx.request_repaint();
        }
    }

    pub fn post_coalesced(
        &self,
        priority: UiPriority,
        key: UiKey,
        action: impl FnOnce(&mut A, &egui::Context) + Send + 'static,
    ) {
        self.post_coalesced_action(priority, key, action);
    }

    pub fn post_coalesced_action(
        &self,
        priority: UiPriority,
        key: UiKey,
        action: impl UiAction<A>,
    ) {
        let wake_ctx = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };
            if inner.closed {
                return;
            }
            inner
                .lane_mut(priority)
                .push_coalesced(key, Box::new(action));
            inner.ctx.clone()
        };
        if let Some(ctx) = wake_ctx {
            ctx.request_repaint();
        }
    }
}

pub struct UiQueue<A> {
    inner: Arc<Mutex<UiQueueInner<A>>>,
}

impl<A> UiQueue<A> {
    pub fn handle(&self) -> UiHandle<A> {
        UiHandle {
            inner: Arc::clone(&self.inner),
        }
    }

    pub fn take_pending(&self) -> Vec<Box<dyn UiAction<A>>> {
        let Ok(mut inner) = self.inner.lock() else {
            return Vec::new();
        };
        let mut pending = Vec::new();
        inner.normal.drain_into(&mut pending);
        inner.low.drain_into(&mut pending);
        pending
    }
}

impl<A> Drop for UiQueue<A> {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.closed = true;
            inner.normal.clear();
            inner.low.clear();
        }
    }
}

pub fn ui_channel<A>() -> (UiHandle<A>, UiQueue<A>) {
    let inner = Arc::new(Mutex::new(UiQueueInner::default()));
    let handle = UiHandle {
        inner: Arc::clone(&inner),
    };
    let queue = UiQueue { inner };
    (handle, queue)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct TaskId(u64);

/// Sends progress updates from a background task back to the UI thread.
///
/// Updates sent after the task has finished are safely ignored.
pub struct ProgressReporter<P> {
    report_ordered: Arc<dyn Fn(P) + Send + Sync>,
    report_latest: Arc<dyn Fn(P) + Send + Sync>,
}

impl<P> Clone for ProgressReporter<P> {
    fn clone(&self) -> Self {
        Self {
            report_ordered: Arc::clone(&self.report_ordered),
            report_latest: Arc::clone(&self.report_latest),
        }
    }
}

impl<P> ProgressReporter<P> {
    /// Delivers every progress event in order (unbounded queue).
    #[allow(dead_code)]
    pub fn report(&self, progress: P) {
        (self.report_ordered)(progress);
    }

    /// Delivers only the most recent progress value, replacing any pending
    /// progress update for this task that has not yet been processed by the UI.
    #[allow(dead_code)]
    pub fn report_latest(&self, progress: P) {
        (self.report_latest)(progress);
    }
}

#[derive(Debug)]
pub enum TaskError {
    Spawn(io::Error),
    Panicked,
}

impl From<TaskError> for AppError {
    fn from(error: TaskError) -> Self {
        match error {
            TaskError::Spawn(io_error) => io_error.into(),
            TaskError::Panicked => {
                AppError::internal("The background operation stopped unexpectedly")
            }
        }
    }
}

pub trait BackgroundTask<A>: Sized + 'static {
    type Input: Send + 'static;
    type State: 'static;
    type Progress: Send + 'static;
    type Output: Send + 'static;

    fn name(&self) -> &'static str {
        "notepad-task"
    }

    fn prepare(self, app: &mut A, ctx: &egui::Context) -> Option<(Self::Input, Self::State)>;

    fn run(input: Self::Input, progress: &ProgressReporter<Self::Progress>) -> Self::Output;

    fn on_progress(
        _state: &mut Self::State,
        _app: &mut A,
        _ctx: &egui::Context,
        _progress: Self::Progress,
    ) {
    }

    fn finish(
        state: Self::State,
        app: &mut A,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    );
}

pub trait HasTaskRunner: Sized + 'static {
    fn task_runner_mut(&mut self) -> &mut TaskRunner<Self>;
}

pub struct TaskRunner<A> {
    queue: UiQueue<A>,
    next_id: u64,
    active: HashMap<TaskId, Box<dyn Any>>,
}

impl<A: 'static> TaskRunner<A> {
    pub fn new(queue: UiQueue<A>) -> Self {
        Self {
            queue,
            next_id: 1,
            active: HashMap::new(),
        }
    }

    pub fn ui_handle(&self) -> UiHandle<A> {
        self.queue.handle()
    }

    pub fn has_active(&self) -> bool {
        !self.active.is_empty()
    }

    fn take_pending(&self) -> Vec<Box<dyn UiAction<A>>> {
        self.queue.take_pending()
    }

    fn allocate_id(&mut self) -> TaskId {
        loop {
            let id = TaskId(self.next_id);
            self.next_id = self.next_id.wrapping_add(1);
            if !self.active.contains_key(&id) {
                return id;
            }
        }
    }

    fn insert<S: 'static>(&mut self, id: TaskId, state: S) {
        self.active.insert(id, Box::new(state));
    }

    fn take<S: 'static>(&mut self, id: TaskId) -> Option<S> {
        let boxed = self.active.remove(&id)?;
        match boxed.downcast::<S>() {
            Ok(state) => Some(*state),
            Err(_) => {
                debug_assert!(false, "TaskId {:?} state type mismatch", id);
                None
            }
        }
    }
}

pub fn drain_ui_queue<A: HasTaskRunner>(app: &mut A, ctx: &egui::Context) {
    let pending = app.task_runner_mut().take_pending();
    for action in pending {
        action.run(app, ctx);
    }
}

pub fn spawn_task<A, T>(app: &mut A, ctx: &egui::Context, task: T) -> bool
where
    A: HasTaskRunner,
    T: BackgroundTask<A>,
{
    let name = task.name();
    let Some((input, state)) = task.prepare(app, ctx) else {
        return false;
    };

    let runner = app.task_runner_mut();
    let id = runner.allocate_id();
    let ui = runner.ui_handle();

    let ordered_ui = ui.clone();
    let latest_ui = ui.clone();
    let progress = ProgressReporter {
        report_ordered: Arc::new(move |value: T::Progress| {
            ordered_ui.post(move |app: &mut A, ctx: &egui::Context| {
                if let Some(mut state) = app.task_runner_mut().take::<T::State>(id) {
                    T::on_progress(&mut state, app, ctx, value);
                    app.task_runner_mut().insert(id, state);
                }
            });
        }),
        report_latest: Arc::new(move |value: T::Progress| {
            latest_ui.post_coalesced(
                UiPriority::Normal,
                UiKey::TaskProgress(id.0),
                move |app: &mut A, ctx: &egui::Context| {
                    if let Some(mut state) = app.task_runner_mut().take::<T::State>(id) {
                        T::on_progress(&mut state, app, ctx, value);
                        app.task_runner_mut().insert(id, state);
                    }
                },
            );
        }),
    };

    let started = thread::Builder::new().name(name.into()).spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(move || T::run(input, &progress))).map_err(
            |payload| {
                log_task_panic(name, payload.as_ref());
                TaskError::Panicked
            },
        );
        ui.post(move |app: &mut A, ctx: &egui::Context| {
            if let Some(state) = app.task_runner_mut().take::<T::State>(id) {
                T::finish(state, app, ctx, result);
            }
        });
    });

    match started {
        Ok(_) => app.task_runner_mut().insert(id, state),
        Err(error) => T::finish(state, app, ctx, Err(TaskError::Spawn(error))),
    }
    true
}

fn log_task_panic(name: &str, payload: &(dyn Any + Send)) {
    let message = if let Some(msg) = payload.downcast_ref::<&str>() {
        *msg
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.as_str()
    } else {
        "unknown panic payload"
    };
    let _ = writeln!(io::stderr(), "Background task '{name}' panicked: {message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    struct TestApp {
        runner: TaskRunner<Self>,
        events: Vec<String>,
        done: bool,
    }

    impl TestApp {
        fn new() -> (Self, UiHandle<Self>) {
            let (handle, queue) = ui_channel();
            let app = Self {
                runner: TaskRunner::new(queue),
                events: Vec::new(),
                done: false,
            };
            (app, handle)
        }

        fn pump_until(&mut self, ctx: &egui::Context, predicate: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !predicate(self) && Instant::now() < deadline {
                drain_ui_queue(self, ctx);
                thread::sleep(Duration::from_millis(5));
            }
            assert!(predicate(self), "condition not met before timeout");
        }
    }

    impl HasTaskRunner for TestApp {
        fn task_runner_mut(&mut self) -> &mut TaskRunner<Self> {
            &mut self.runner
        }
    }

    struct CountingTask {
        steps: Vec<&'static str>,
    }

    impl BackgroundTask<TestApp> for CountingTask {
        type Input = Vec<&'static str>;
        type State = usize;
        type Progress = &'static str;
        type Output = usize;

        fn prepare(self, app: &mut TestApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
            app.events.push("prepare".into());
            Some((self.steps, 0))
        }

        fn run(input: Self::Input, progress: &ProgressReporter<Self::Progress>) -> Self::Output {
            for step in &input {
                progress.report(*step);
            }
            input.len()
        }

        fn on_progress(
            seen: &mut Self::State,
            app: &mut TestApp,
            _ctx: &egui::Context,
            progress: Self::Progress,
        ) {
            *seen += 1;
            app.events.push(format!("progress:{progress}"));
        }

        fn finish(
            seen: Self::State,
            app: &mut TestApp,
            _ctx: &egui::Context,
            result: Result<Self::Output, TaskError>,
        ) {
            let count = result.unwrap();
            app.events.push(format!("finish:{count}:seen={seen}"));
            app.done = true;
        }
    }

    struct LatestProgressTask {
        gate: mpsc::Receiver<()>,
    }

    impl BackgroundTask<TestApp> for LatestProgressTask {
        type Input = mpsc::Receiver<()>;
        type State = ();
        type Progress = usize;
        type Output = ProgressReporter<usize>;

        fn prepare(self, _app: &mut TestApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
            Some((self.gate, ()))
        }

        fn run(gate: Self::Input, progress: &ProgressReporter<Self::Progress>) -> Self::Output {
            for step in 1..=10 {
                progress.report_latest(step);
            }
            let _ = gate.recv_timeout(Duration::from_secs(2));
            progress.clone()
        }

        fn on_progress(
            _state: &mut Self::State,
            app: &mut TestApp,
            _ctx: &egui::Context,
            progress: Self::Progress,
        ) {
            app.events.push(format!("latest:{progress}"));
        }

        fn finish(
            _state: Self::State,
            app: &mut TestApp,
            _ctx: &egui::Context,
            result: Result<Self::Output, TaskError>,
        ) {
            let reporter = result.unwrap();
            // Reporting after finish must be safely ignored.
            reporter.report(999);
            reporter.report_latest(1000);
            app.events.push("finished".into());
            app.done = true;
        }
    }

    struct CanceledTask;

    impl BackgroundTask<TestApp> for CanceledTask {
        type Input = ();
        type State = ();
        type Progress = ();
        type Output = ();

        fn prepare(self, app: &mut TestApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
            app.events.push("canceled".into());
            None
        }

        fn run(_input: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
            unreachable!("canceled task should not run")
        }

        fn finish(
            _state: Self::State,
            _app: &mut TestApp,
            _ctx: &egui::Context,
            _result: Result<Self::Output, TaskError>,
        ) {
            unreachable!("canceled task should not finish")
        }
    }

    struct PanickingTask;

    impl BackgroundTask<TestApp> for PanickingTask {
        type Input = ();
        type State = ();
        type Progress = ();
        type Output = ();

        fn prepare(self, _app: &mut TestApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
            Some(((), ()))
        }

        fn run(_input: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
            panic!("boom");
        }

        fn finish(
            _state: Self::State,
            app: &mut TestApp,
            _ctx: &egui::Context,
            result: Result<Self::Output, TaskError>,
        ) {
            assert!(matches!(result, Err(TaskError::Panicked)));
            app.events.push("panicked".into());
            app.done = true;
        }
    }

    struct ChainedTask {
        label: &'static str,
        next: Option<&'static str>,
    }

    impl BackgroundTask<TestApp> for ChainedTask {
        type Input = &'static str;
        type State = Option<&'static str>;
        type Progress = ();
        type Output = &'static str;

        fn prepare(self, _app: &mut TestApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
            Some((self.label, self.next))
        }

        fn run(label: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
            label
        }

        fn finish(
            next: Self::State,
            app: &mut TestApp,
            ctx: &egui::Context,
            result: Result<Self::Output, TaskError>,
        ) {
            app.events.push(result.unwrap().into());
            if let Some(next_label) = next {
                spawn_task(
                    app,
                    ctx,
                    ChainedTask {
                        label: next_label,
                        next: None,
                    },
                );
            } else {
                app.done = true;
            }
        }
    }

    #[test]
    fn runs_prepare_background_progress_and_finish_in_order() {
        let (mut app, handle) = TestApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        assert!(spawn_task(
            &mut app,
            &ctx,
            CountingTask {
                steps: vec!["one", "two"],
            },
        ));
        app.pump_until(&ctx, |app| app.done);

        assert_eq!(
            app.events,
            vec!["prepare", "progress:one", "progress:two", "finish:2:seen=2"]
        );
        assert!(!app.runner.has_active());
    }

    #[test]
    fn report_latest_coalesces_and_ignores_late_progress_after_finish() {
        let (mut app, handle) = TestApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        let (tx, rx) = mpsc::channel();
        assert!(spawn_task(&mut app, &ctx, LatestProgressTask { gate: rx }));
        // Wait for the background thread to push all 10 updates before draining.
        app.pump_until(&ctx, |app| app.events.iter().any(|e| e == "latest:10"));
        assert!(
            app.events.len() < 10,
            "expected coalescing, got {:?}",
            app.events
        );

        tx.send(()).unwrap();
        app.pump_until(&ctx, |app| app.done);
        drain_ui_queue(&mut app, &ctx);

        assert_eq!(app.events.last().map(String::as_str), Some("finished"));
        assert!(!app.runner.has_active());
    }

    #[test]
    fn prepare_returning_none_cancels_task() {
        let (mut app, _handle) = TestApp::new();
        let ctx = egui::Context::default();
        assert!(!spawn_task(&mut app, &ctx, CanceledTask));
        drain_ui_queue(&mut app, &ctx);
        assert_eq!(app.events, vec!["canceled"]);
        assert!(!app.runner.has_active());
    }

    #[test]
    fn panic_in_background_task_is_delivered_to_finish() {
        let (mut app, handle) = TestApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        assert!(spawn_task(&mut app, &ctx, PanickingTask));
        app.pump_until(&ctx, |app| app.done);
        assert_eq!(app.events, vec!["panicked"]);
        assert!(!app.runner.has_active());
    }

    #[test]
    fn chained_and_parallel_tasks_complete_without_leaking_active_entries() {
        let (mut app, handle) = TestApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        spawn_task(
            &mut app,
            &ctx,
            ChainedTask {
                label: "first",
                next: Some("second"),
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            CountingTask {
                steps: vec!["parallel"],
            },
        );

        app.pump_until(&ctx, |app| !app.runner.has_active());
        assert!(app.events.contains(&"first".to_owned()));
        assert!(app.events.contains(&"second".to_owned()));
        assert!(app.events.contains(&"finish:1:seen=1".to_owned()));
    }

    #[test]
    fn ui_actions_posted_before_attach_survive_and_run_in_order() {
        let (mut app, handle) = TestApp::new();
        handle.post(|app, _| app.events.push("first".into()));
        handle.post(|app, _| app.events.push("second".into()));

        let ctx = egui::Context::default();
        handle.attach(ctx.clone());
        drain_ui_queue(&mut app, &ctx);

        assert_eq!(app.events, vec!["first", "second"]);
    }

    #[test]
    fn normal_priority_runs_before_low_priority() {
        let (mut app, handle) = TestApp::new();
        handle.post_with_priority(UiPriority::Low, |app, _| {
            app.events.push("low".into());
        });
        handle.post(|app, _| app.events.push("normal".into()));

        let ctx = egui::Context::default();
        drain_ui_queue(&mut app, &ctx);

        assert_eq!(app.events, vec!["normal", "low"]);
    }

    #[test]
    fn coalesced_actions_replace_and_drop_previous_pending_action() {
        let (mut app, handle) = TestApp::new();
        let (old_tx, old_rx) = mpsc::channel::<()>();
        let (new_tx, new_rx) = mpsc::channel::<()>();

        handle.post_coalesced(UiPriority::Low, UiKey::Static("key"), move |app, _| {
            app.events.push("old".into());
            let _ = old_tx.send(());
        });
        handle.post_coalesced(UiPriority::Low, UiKey::Static("key"), move |app, _| {
            app.events.push("new".into());
            let _ = new_tx.send(());
        });

        assert_eq!(old_rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(new_rx.try_recv(), Err(mpsc::TryRecvError::Empty));

        let ctx = egui::Context::default();
        drain_ui_queue(&mut app, &ctx);

        assert_eq!(app.events, vec!["new"]);
        assert_eq!(new_rx.try_recv(), Ok(()));
    }

    #[test]
    fn dropping_queue_immediately_drops_pending_and_future_actions() {
        let (handle, queue) = ui_channel::<TestApp>();
        let (pending_tx, pending_rx) = mpsc::channel::<()>();
        handle.post(move |_, _| {
            let _ = pending_tx.send(());
        });
        drop(queue);
        assert_eq!(pending_rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));

        let (after_tx, after_rx) = mpsc::channel::<()>();
        handle.post(move |_, _| {
            let _ = after_tx.send(());
        });
        assert_eq!(after_rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
