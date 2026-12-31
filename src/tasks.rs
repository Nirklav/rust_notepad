use std::any::Any;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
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

struct PriorityLane<A> {
    fifo: VecDeque<Box<dyn UiAction<A>>>,
    coalesced_order: VecDeque<&'static str>,
    coalesced: HashMap<&'static str, Box<dyn UiAction<A>>>,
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

    fn push_coalesced(
        &mut self,
        key: &'static str,
        action: Box<dyn UiAction<A>>,
    ) -> Option<Box<dyn UiAction<A>>> {
        let replaced = self.coalesced.insert(key, action);
        if replaced.is_none() {
            self.coalesced_order.push_back(key);
        }
        replaced
    }

    fn drain_into(&mut self, out: &mut Vec<Box<dyn UiAction<A>>>) {
        out.extend(self.fifo.drain(..));
        for key in self.coalesced_order.drain(..) {
            if let Some(action) = self.coalesced.remove(&key) {
                out.push(action);
            }
        }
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
        key: &'static str,
        action: impl FnOnce(&mut A, &egui::Context) + Send + 'static,
    ) {
        self.post_coalesced_action(priority, key, action);
    }

    pub fn post_coalesced_action(
        &self,
        priority: UiPriority,
        key: &'static str,
        action: impl UiAction<A>,
    ) {
        let (wake_ctx, replaced) = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };
            if inner.closed {
                return;
            }
            let replaced = inner
                .lane_mut(priority)
                .push_coalesced(key, Box::new(action));
            (inner.ctx.clone(), replaced)
        };
        drop(replaced);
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
        let mut dropped = Vec::new();
        if let Ok(mut inner) = self.inner.lock() {
            inner.closed = true;
            inner.normal.drain_into(&mut dropped);
            inner.low.drain_into(&mut dropped);
        }
        drop(dropped);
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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ResourceAccess<R> {
    Shared(R),
    Exclusive(R),
}

impl<R> ResourceAccess<R> {
    pub fn resource(&self) -> &R {
        match self {
            Self::Shared(resource) | Self::Exclusive(resource) => resource,
        }
    }

    pub fn is_exclusive(&self) -> bool {
        matches!(self, Self::Exclusive(_))
    }
}

struct ResourceLocks<'a, R> {
    shared: HashSet<&'a R>,
    exclusive: HashSet<&'a R>,
}

impl<'a, R: Eq + Hash> ResourceLocks<'a, R> {
    fn new() -> Self {
        Self {
            shared: HashSet::new(),
            exclusive: HashSet::new(),
        }
    }

    fn extend(&mut self, accesses: &'a [ResourceAccess<R>]) {
        for access in accesses {
            match access {
                ResourceAccess::Shared(res) => {
                    self.shared.insert(res);
                }
                ResourceAccess::Exclusive(res) => {
                    self.exclusive.insert(res);
                }
            }
        }
    }

    fn conflicts(&self, accesses: &[ResourceAccess<R>]) -> bool {
        accesses.iter().any(|access| match access {
            ResourceAccess::Shared(res) => self.exclusive.contains(res),
            ResourceAccess::Exclusive(res) => {
                self.exclusive.contains(res) || self.shared.contains(res)
            }
        })
    }
}

pub trait BackgroundTask<A: HasTaskRunner>: Sized + 'static {
    type Input: Send + 'static;
    type State: 'static;
    type Output: Send + 'static;

    fn name(&self) -> &'static str {
        "notepad-task"
    }

    fn status(&self) -> &'static str {
        ""
    }

    fn important(&self) -> bool {
        false
    }

    fn resources(&self) -> Vec<ResourceAccess<A::Resource>> {
        Vec::new()
    }

    fn dedup_key(&self) -> Option<&'static str> {
        None
    }

    fn prepare(self, app: &mut A, ctx: &egui::Context) -> Option<(Self::Input, Self::State)>;

    fn run(input: Self::Input) -> Self::Output;

    fn finish(
        state: Self::State,
        app: &mut A,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    );
}

pub trait HasTaskRunner: Sized + 'static {
    type Resource: Eq + Hash + Clone + 'static;

    fn task_runner_mut(&mut self) -> &mut TaskRunner<Self, Self::Resource>;
}

struct ActiveTask<R> {
    state: Box<dyn Any>,
    status: &'static str,
    important: bool,
    resources: Vec<ResourceAccess<R>>,
}

type TaskStarter<A> = Box<dyn FnOnce(&mut A, &egui::Context)>;

struct PendingTask<A, R> {
    status: &'static str,
    important: bool,
    resources: Vec<ResourceAccess<R>>,
    dedup_key: Option<&'static str>,
    starter: TaskStarter<A>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TaskStatus {
    pub label: &'static str,
    pub queued: bool,
}

pub struct TaskRunner<A, R = ()> {
    queue: UiQueue<A>,
    next_id: u64,
    active_order: Vec<TaskId>,
    active: HashMap<TaskId, ActiveTask<R>>,
    pending: VecDeque<PendingTask<A, R>>,
}

impl<A: 'static, R: Eq + Hash + Clone + 'static> TaskRunner<A, R> {
    pub fn new(queue: UiQueue<A>) -> Self {
        Self {
            queue,
            next_id: 1,
            active_order: Vec::new(),
            active: HashMap::new(),
            pending: VecDeque::new(),
        }
    }

    pub fn ui_handle(&self) -> UiHandle<A> {
        self.queue.handle()
    }

    #[cfg(test)]
    pub fn has_active(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn has_important(&self) -> bool {
        self.active.values().any(|task| task.important)
            || self.pending.iter().any(|task| task.important)
    }

    pub fn is_resource_busy(&self, resource: &R) -> bool {
        self.active
            .values()
            .any(|task| task.resources.iter().any(|access| access.resource() == resource))
            || self.pending.iter().any(|task| {
                task.resources
                    .iter()
                    .any(|access| access.resource() == resource)
            })
    }

    pub fn is_resource_exclusive(&self, resource: &R) -> bool {
        self.active.values().any(|task| {
            task.resources
                .iter()
                .any(|access| access.is_exclusive() && access.resource() == resource)
        }) || self.pending.iter().any(|task| {
            task.resources
                .iter()
                .any(|access| access.is_exclusive() && access.resource() == resource)
        })
    }

    pub fn statuses(&self) -> Vec<TaskStatus> {
        let mut out = Vec::new();
        for id in &self.active_order {
            if let Some(task) = self.active.get(id) {
                if !task.status.is_empty() {
                    out.push(TaskStatus {
                        label: task.status,
                        queued: false,
                    });
                }
            }
        }
        for task in &self.pending {
            if !task.status.is_empty() {
                out.push(TaskStatus {
                    label: task.status,
                    queued: true,
                });
            }
        }
        out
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

    fn insert<S: 'static>(
        &mut self,
        id: TaskId,
        state: S,
        status: &'static str,
        important: bool,
        resources: Vec<ResourceAccess<R>>,
    ) {
        self.active_order.push(id);
        self.active.insert(
            id,
            ActiveTask {
                state: Box::new(state),
                status,
                important,
                resources,
            },
        );
    }

    fn take<S: 'static>(&mut self, id: TaskId) -> Option<S> {
        let entry = self.active.remove(&id)?;
        self.active_order.retain(|&active_id| active_id != id);
        match entry.state.downcast::<S>() {
            Ok(state) => Some(*state),
            Err(_) => {
                debug_assert!(false, "TaskId {:?} state type mismatch", id);
                None
            }
        }
    }

    fn can_start_now(&self, resources: &[ResourceAccess<R>]) -> bool {
        let mut blocked = ResourceLocks::new();
        for task in self.active.values() {
            blocked.extend(&task.resources);
        }
        for task in &self.pending {
            blocked.extend(&task.resources);
        }
        !blocked.conflicts(resources)
    }
}

pub fn drain_ui_queue<A: HasTaskRunner>(app: &mut A, ctx: &egui::Context) {
    let pending = app.task_runner_mut().take_pending();
    for action in pending {
        action.run(app, ctx);
    }
}

fn start_task_now<A, T>(
    app: &mut A,
    ctx: &egui::Context,
    task: T,
    resources: Vec<ResourceAccess<A::Resource>>,
) -> bool
where
    A: HasTaskRunner,
    T: BackgroundTask<A>,
{
    let name = task.name();
    let status = task.status();
    let important = task.important();
    let Some((input, state)) = task.prepare(app, ctx) else {
        return false;
    };

    let runner = app.task_runner_mut();
    let id = runner.allocate_id();
    let ui = runner.ui_handle();

    let started = thread::Builder::new().name(name.into()).spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(move || T::run(input))).map_err(|payload| {
            log_task_panic(name, payload.as_ref());
            TaskError::Panicked
        });
        ui.post(move |app: &mut A, ctx: &egui::Context| {
            if let Some(state) = app.task_runner_mut().take::<T::State>(id) {
                T::finish(state, app, ctx, result);
                pump_pending_tasks(app, ctx);
            }
        });
    });

    match started {
        Ok(_) => app
            .task_runner_mut()
            .insert(id, state, status, important, resources),
        Err(error) => {
            T::finish(state, app, ctx, Err(TaskError::Spawn(error)));
        }
    }
    true
}

fn pump_pending_tasks<A: HasTaskRunner>(app: &mut A, ctx: &egui::Context) {
    loop {
        let next_index = {
            let runner = app.task_runner_mut();
            let mut blocked = ResourceLocks::new();
            for task in runner.active.values() {
                blocked.extend(&task.resources);
            }

            let mut found = None;
            for (idx, pending) in runner.pending.iter().enumerate() {
                if !blocked.conflicts(&pending.resources) {
                    found = Some(idx);
                    break;
                }
                blocked.extend(&pending.resources);
            }
            found
        };

        let Some(idx) = next_index else {
            break;
        };
        let Some(pending) = app.task_runner_mut().pending.remove(idx) else {
            break;
        };
        (pending.starter)(app, ctx);
    }
}

pub fn spawn_task<A, T>(app: &mut A, ctx: &egui::Context, task: T) -> bool
where
    A: HasTaskRunner,
    T: BackgroundTask<A>,
{
    let resources = task.resources();
    let dedup_key = task.dedup_key();

    let replaced = dedup_key
        .and_then(|key| {
            let runner = app.task_runner_mut();
            runner
                .pending
                .iter()
                .position(|entry| entry.dedup_key == Some(key))
                .and_then(|idx| runner.pending.remove(idx))
        })
        .is_some();

    if replaced {
        pump_pending_tasks(app, ctx);
    }

    if app.task_runner_mut().can_start_now(&resources) {
        return start_task_now(app, ctx, task, resources);
    }

    let pending_resources = resources.clone();
    let pending = PendingTask {
        status: task.status(),
        important: task.important(),
        resources: pending_resources,
        dedup_key,
        starter: Box::new(move |app, ctx| {
            start_task_now(app, ctx, task, resources);
        }),
    };

    if let Some(key) = dedup_key {
        app.task_runner_mut()
            .pending
            .retain(|entry| entry.dedup_key != Some(key));
    }
    app.task_runner_mut().pending.push_back(pending);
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
        type Resource = ();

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
        type Output = usize;

        fn prepare(
            self,
            app: &mut TestApp,
            _ctx: &egui::Context,
        ) -> Option<(Self::Input, Self::State)> {
            app.events.push("prepare".into());
            let expected = self.steps.len();
            Some((self.steps, expected))
        }

        fn run(input: Self::Input) -> Self::Output {
            input.len()
        }

        fn finish(
            expected: Self::State,
            app: &mut TestApp,
            _ctx: &egui::Context,
            result: Result<Self::Output, TaskError>,
        ) {
            let count = result.unwrap();
            app.events.push(format!("finish:{count}:expected={expected}"));
            app.done = true;
        }
    }

    struct CanceledTask;

    impl BackgroundTask<TestApp> for CanceledTask {
        type Input = ();
        type State = ();
        type Output = ();

        fn prepare(
            self,
            app: &mut TestApp,
            _ctx: &egui::Context,
        ) -> Option<(Self::Input, Self::State)> {
            app.events.push("canceled".into());
            None
        }

        fn run(_input: Self::Input) -> Self::Output {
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
        type Output = ();

        fn prepare(
            self,
            _app: &mut TestApp,
            _ctx: &egui::Context,
        ) -> Option<(Self::Input, Self::State)> {
            Some(((), ()))
        }

        fn run(_input: Self::Input) -> Self::Output {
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
        type Output = &'static str;

        fn prepare(
            self,
            _app: &mut TestApp,
            _ctx: &egui::Context,
        ) -> Option<(Self::Input, Self::State)> {
            Some((self.label, self.next))
        }

        fn run(label: Self::Input) -> Self::Output {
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
    fn runs_prepare_background_and_finish_in_order() {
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

        assert_eq!(app.events, vec!["prepare", "finish:2:expected=2"]);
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
        assert!(app.events.contains(&"finish:1:expected=1".to_owned()));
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

        handle.post_coalesced(UiPriority::Low, "key", move |app, _| {
            app.events.push("old".into());
            let _ = old_tx.send(());
        });
        handle.post_coalesced(UiPriority::Low, "key", move |app, _| {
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

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    enum TestResource {
        Dir,
        File(u64),
        Remote,
    }

    struct ResourceApp {
        runner: TaskRunner<Self, TestResource>,
        events: Vec<String>,
    }

    impl ResourceApp {
        fn new() -> (Self, UiHandle<Self>) {
            let (handle, queue) = ui_channel();
            (
                Self {
                    runner: TaskRunner::new(queue),
                    events: Vec::new(),
                },
                handle,
            )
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

    impl HasTaskRunner for ResourceApp {
        type Resource = TestResource;

        fn task_runner_mut(&mut self) -> &mut TaskRunner<Self, Self::Resource> {
            &mut self.runner
        }
    }

    struct GatedTask {
        label: &'static str,
        status: &'static str,
        important: bool,
        resources: Vec<ResourceAccess<TestResource>>,
        dedup_key: Option<&'static str>,
        gate: Option<mpsc::Receiver<()>>,
    }

    impl BackgroundTask<ResourceApp> for GatedTask {
        type Input = Option<mpsc::Receiver<()>>;
        type State = &'static str;
        type Output = ();

        fn status(&self) -> &'static str {
            self.status
        }

        fn important(&self) -> bool {
            self.important
        }

        fn resources(&self) -> Vec<ResourceAccess<TestResource>> {
            self.resources.clone()
        }

        fn dedup_key(&self) -> Option<&'static str> {
            self.dedup_key
        }

        fn prepare(
            self,
            app: &mut ResourceApp,
            _ctx: &egui::Context,
        ) -> Option<(Self::Input, Self::State)> {
            app.events.push(format!("start:{}", self.label));
            Some((self.gate, self.label))
        }

        fn run(gate: Self::Input) -> Self::Output {
            if let Some(rx) = gate {
                let _ = rx.recv_timeout(Duration::from_secs(2));
            }
        }

        fn finish(
            label: Self::State,
            app: &mut ResourceApp,
            _ctx: &egui::Context,
            _result: Result<Self::Output, TaskError>,
        ) {
            app.events.push(format!("finish:{label}"));
        }
    }

    #[test]
    fn resource_queue_serializes_conflicting_tasks_and_runs_independent_ones_in_parallel() {
        let (mut app, handle) = ResourceApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        let (tx1, rx1) = mpsc::channel();
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file1",
                status: "Locking file 1",
                important: true,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(1)),
                ],
                dedup_key: None,
                gate: Some(rx1),
            },
        );
        // Exclusive Dir conflicts with Shared Dir -> queued.
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "all",
                status: "Saving all",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: Some("save"),
                gate: None,
            },
        );
        // Independent Remote resource -> starts immediately even while `all` is queued.
        let (tx_remote, rx_remote) = mpsc::channel();
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "remote",
                status: "Downloading",
                important: false,
                resources: vec![ResourceAccess::Exclusive(TestResource::Remote)],
                dedup_key: None,
                gate: Some(rx_remote),
            },
        );
        // Shared Dir + File(2) conflicts with queued Exclusive Dir -> must wait behind `all` (no writer starvation).
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file2",
                status: "Locking file 2",
                important: false,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(2)),
                ],
                dedup_key: None,
                gate: None,
            },
        );

        assert_eq!(app.events, vec!["start:file1", "start:remote"]);
        assert!(app.runner.has_important());
        assert!(app.runner.is_resource_busy(&TestResource::File(1)));
        assert!(app.runner.is_resource_busy(&TestResource::File(2)));
        assert!(app.runner.is_resource_busy(&TestResource::Dir));
        assert!(app.runner.is_resource_exclusive(&TestResource::Dir));
        assert_eq!(
            app.runner.statuses(),
            vec![
                TaskStatus {
                    label: "Locking file 1",
                    queued: false,
                },
                TaskStatus {
                    label: "Downloading",
                    queued: false,
                },
                TaskStatus {
                    label: "Saving all",
                    queued: true,
                },
                TaskStatus {
                    label: "Locking file 2",
                    queued: true,
                },
            ]
        );

        tx1.send(()).unwrap();
        app.pump_until(&ctx, |app| app.events.iter().any(|e| e == "finish:file2"));

        // `all` must start only after `file1` finished, and `file2` only after `all` finished.
        let pos = |event: &str| app.events.iter().position(|e| e == event).unwrap();
        assert!(pos("finish:file1") < pos("start:all"));
        assert!(pos("finish:all") < pos("start:file2"));

        // Only `remote` (important = false) is still active.
        assert!(app.runner.has_active());
        assert!(!app.runner.has_important());

        tx_remote.send(()).unwrap();
        app.pump_until(&ctx, |app| !app.runner.has_active());
    }

    #[test]
    fn dedup_key_moves_replaced_task_to_back_preserving_order() {
        let (mut app, handle) = ResourceApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        let (tx, rx) = mpsc::channel();
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "save-1",
                status: "Saving 1",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: Some("save"),
                gate: Some(rx),
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "backup-1",
                status: "Backup 1",
                important: true,
                resources: vec![
                    ResourceAccess::Exclusive(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::Remote),
                ],
                dedup_key: Some("backup"),
                gate: None,
            },
        );
        // Second save + backup while save-1 is still running:
        // backup-2 must replace backup-1 at the back so save-2 runs BEFORE backup-2.
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "save-2",
                status: "Saving 2",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: Some("save"),
                gate: None,
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "backup-2",
                status: "Backup 2",
                important: true,
                resources: vec![
                    ResourceAccess::Exclusive(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::Remote),
                ],
                dedup_key: Some("backup"),
                gate: None,
            },
        );

        assert_eq!(
            app.runner
                .statuses()
                .iter()
                .map(|s| s.label)
                .collect::<Vec<_>>(),
            vec!["Saving 1", "Saving 2", "Backup 2"]
        );

        tx.send(()).unwrap();
        app.pump_until(&ctx, |app| !app.runner.has_active());
        assert_eq!(
            app.events,
            vec![
                "start:save-1",
                "finish:save-1",
                "start:save-2",
                "finish:save-2",
                "start:backup-2",
                "finish:backup-2",
            ]
        );
    }

    #[test]
    fn shared_accesses_run_in_parallel_and_block_exclusive_until_all_finish() {
        let (mut app, handle) = ResourceApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        let (tx1, rx1) = mpsc::channel();
        let (tx2, rx2) = mpsc::channel();
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file1",
                status: "Unlocking 1",
                important: false,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(1)),
                ],
                dedup_key: None,
                gate: Some(rx1),
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file2",
                status: "Unlocking 2",
                important: false,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(2)),
                ],
                dedup_key: None,
                gate: Some(rx2),
            },
        );

        // Both shared-Dir tasks on different files start immediately in parallel.
        assert_eq!(app.events, vec!["start:file1", "start:file2"]);
        assert!(app.runner.is_resource_busy(&TestResource::Dir));
        assert!(!app.runner.is_resource_exclusive(&TestResource::Dir));

        // Exclusive Dir waits for both shared tasks.
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "save",
                status: "Saving",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: None,
                gate: None,
            },
        );
        assert!(app.runner.is_resource_exclusive(&TestResource::Dir));
        assert_eq!(app.events, vec!["start:file1", "start:file2"]);

        tx1.send(()).unwrap();
        app.pump_until(&ctx, |app| app.events.iter().any(|e| e == "finish:file1"));
        assert!(!app.events.iter().any(|e| e == "start:save"));

        tx2.send(()).unwrap();
        app.pump_until(&ctx, |app| !app.runner.has_active());
        let pos = |event: &str| app.events.iter().position(|e| e == event).unwrap();
        assert!(pos("finish:file1") < pos("start:save"));
        assert!(pos("finish:file2") < pos("start:save"));
    }

    #[test]
    fn wakes_multiple_queued_shared_tasks_in_parallel_and_prevents_reader_starvation() {
        let (mut app, handle) = ResourceApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        let (tx_save1, rx_save1) = mpsc::channel();
        let (tx_f1, rx_f1) = mpsc::channel();
        let (tx_f2, rx_f2) = mpsc::channel();

        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "save1",
                status: "Saving 1",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: None,
                gate: Some(rx_save1),
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file1",
                status: "Unlocking 1",
                important: false,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(1)),
                ],
                dedup_key: None,
                gate: Some(rx_f1),
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file2",
                status: "Unlocking 2",
                important: false,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(2)),
                ],
                dedup_key: None,
                gate: Some(rx_f2),
            },
        );
        // Second exclusive arrives behind queued shared tasks -> must not starve them.
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "save2",
                status: "Saving 2",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: None,
                gate: None,
            },
        );

        assert_eq!(app.events, vec!["start:save1"]);

        tx_save1.send(()).unwrap();
        app.pump_until(&ctx, |app| {
            app.events.iter().any(|e| e == "start:file1")
                && app.events.iter().any(|e| e == "start:file2")
        });
        assert!(!app.events.iter().any(|e| e == "start:save2"));

        tx_f1.send(()).unwrap();
        tx_f2.send(()).unwrap();
        app.pump_until(&ctx, |app| !app.runner.has_active());

        let pos = |event: &str| app.events.iter().position(|e| e == event).unwrap();
        assert!(pos("finish:save1") < pos("start:file1"));
        assert!(pos("finish:save1") < pos("start:file2"));
        assert!(pos("finish:file1") < pos("start:save2"));
        assert!(pos("finish:file2") < pos("start:save2"));
    }

    #[test]
    fn dedup_replacement_unblocks_waiting_shared_task_before_requeued_exclusive() {
        let (mut app, handle) = ResourceApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        let (tx_f1, rx_f1) = mpsc::channel();
        let (tx_f2, rx_f2) = mpsc::channel();

        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file1",
                status: "Unlocking 1",
                important: false,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(1)),
                ],
                dedup_key: None,
                gate: Some(rx_f1),
            },
        );
        // Queued exclusive blocks subsequent shared file2.
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "save-1",
                status: "Saving 1",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: Some("save"),
                gate: None,
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "file2",
                status: "Unlocking 2",
                important: false,
                resources: vec![
                    ResourceAccess::Shared(TestResource::Dir),
                    ResourceAccess::Exclusive(TestResource::File(2)),
                ],
                dedup_key: None,
                gate: Some(rx_f2),
            },
        );
        assert_eq!(app.events, vec!["start:file1"]);

        // Replacing `save-1` moves it to the back, so `file2` can now start in parallel with `file1`.
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "save-2",
                status: "Saving 2",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: Some("save"),
                gate: None,
            },
        );
        assert_eq!(app.events, vec!["start:file1", "start:file2"]);

        tx_f1.send(()).unwrap();
        tx_f2.send(()).unwrap();
        app.pump_until(&ctx, |app| !app.runner.has_active());

        let pos = |event: &str| app.events.iter().position(|e| e == event).unwrap();
        assert!(pos("finish:file1") < pos("start:save-2"));
        assert!(pos("finish:file2") < pos("start:save-2"));
        assert!(!app.events.iter().any(|e| e == "start:save-1"));
    }

    struct CanceledResourceTask {
        resources: Vec<ResourceAccess<TestResource>>,
    }

    impl BackgroundTask<ResourceApp> for CanceledResourceTask {
        type Input = ();
        type State = ();
        type Output = ();

        fn resources(&self) -> Vec<ResourceAccess<TestResource>> {
            self.resources.clone()
        }

        fn prepare(
            self,
            app: &mut ResourceApp,
            _ctx: &egui::Context,
        ) -> Option<(Self::Input, Self::State)> {
            app.events.push("canceled".into());
            None
        }

        fn run(_input: Self::Input) -> Self::Output {
            unreachable!()
        }

        fn finish(
            _state: Self::State,
            _app: &mut ResourceApp,
            _ctx: &egui::Context,
            _result: Result<Self::Output, TaskError>,
        ) {
            unreachable!()
        }
    }

    #[test]
    fn canceled_queued_task_unblocks_subsequent_pending_tasks() {
        let (mut app, handle) = ResourceApp::new();
        let ctx = egui::Context::default();
        handle.attach(ctx.clone());

        let (tx, rx) = mpsc::channel();
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "first",
                status: "First",
                important: true,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: None,
                gate: Some(rx),
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            CanceledResourceTask {
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
            },
        );
        spawn_task(
            &mut app,
            &ctx,
            GatedTask {
                label: "third",
                status: "Third",
                important: false,
                resources: vec![ResourceAccess::Exclusive(TestResource::Dir)],
                dedup_key: None,
                gate: None,
            },
        );

        tx.send(()).unwrap();
        app.pump_until(&ctx, |app| !app.runner.has_active());
        assert_eq!(
            app.events,
            vec!["start:first", "finish:first", "canceled", "start:third", "finish:third"]
        );
    }
}
