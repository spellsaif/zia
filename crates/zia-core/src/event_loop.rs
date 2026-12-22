//! Thread-local event loop state connecting JS ops to `compio`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::path::PathBuf;
use std::rc::Rc;
use std::task::{Poll, Waker};
use std::time::Duration;

use lumen::embed::{Ctx, Value};

use crate::promise::{HostValue, PromiseId, PromiseTable};

/// Monotonic, never-reused identifier for a scheduled timer (starts at 1).
pub type TimerId = u64;

/// A scheduled `setTimeout` / `setInterval` callback entry.
pub struct TimerEntry {
    pub callback: Value,
    pub args: Vec<Value>,
    pub repeat: Option<Duration>,
}

/// Pure-Rust command queued during JS execution and submitted to `compio` on the loop turn.
pub enum AsyncCommand {
    Sleep {
        id: TimerId,
        duration: Duration,
    },
    SettlePromiseAfter {
        id: PromiseId,
        duration: Duration,
        outcome: Result<HostValue, String>,
    },
    ReadFile {
        id: PromiseId,
        path: PathBuf,
    },
    ReadTextFile {
        id: PromiseId,
        path: PathBuf,
    },
    WriteFile {
        id: PromiseId,
        path: PathBuf,
        data: Vec<u8>,
    },
    Stat {
        id: PromiseId,
        path: PathBuf,
    },
}

/// Event delivered back to the JS thread when a `compio` future completes.
pub enum CompletionEvent {
    FireTimer {
        id: TimerId,
    },
    SettlePromise {
        id: PromiseId,
        outcome: Result<HostValue, String>,
    },
}

/// Thread-local completion queue shared between spawned `compio` futures and the loop driver.
#[derive(Default)]
pub struct CompletionQueue {
    events: RefCell<VecDeque<CompletionEvent>>,
    waker: RefCell<Option<Waker>>,
    in_flight: Cell<usize>,
}

impl CompletionQueue {
    pub fn mark_spawned(&self) {
        self.in_flight.set(self.in_flight.get() + 1);
    }

    pub fn has_in_flight_or_ready(&self) -> bool {
        self.in_flight.get() > 0 || !self.events.borrow().is_empty()
    }

    pub fn push(&self, event: CompletionEvent) {
        self.in_flight.set(self.in_flight.get().saturating_sub(1));
        self.events.borrow_mut().push_back(event);
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    pub fn pop(&self) -> Option<CompletionEvent> {
        self.events.borrow_mut().pop_front()
    }

    pub async fn wait_for_event(&self) {
        poll_fn(|cx| {
            if !self.events.borrow().is_empty() {
                Poll::Ready(())
            } else {
                *self.waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }
}

/// Thread-local timer registry and pending `compio` command queue stored in `OpState`.
#[derive(Default)]
pub struct EventLoopState {
    next_timer_id: TimerId,
    timers: HashMap<TimerId, TimerEntry>,
    commands: VecDeque<AsyncCommand>,
}

impl EventLoopState {
    pub fn schedule_timer(
        &mut self,
        callback: Value,
        args: Vec<Value>,
        delay: Duration,
        repeat: Option<Duration>,
    ) -> TimerId {
        self.next_timer_id += 1;
        let id = self.next_timer_id;
        self.timers.insert(
            id,
            TimerEntry {
                callback,
                args,
                repeat,
            },
        );
        self.commands.push_back(AsyncCommand::Sleep {
            id,
            duration: delay,
        });
        id
    }

    pub fn cancel_timer(&mut self, id: TimerId) -> bool {
        self.timers.remove(&id).is_some()
    }

    pub fn queue_command(&mut self, cmd: AsyncCommand) {
        self.commands.push_back(cmd);
    }

    pub fn drain_commands(&mut self) -> VecDeque<AsyncCommand> {
        std::mem::take(&mut self.commands)
    }

    pub fn has_commands(&self) -> bool {
        !self.commands.is_empty()
    }

    pub fn has_timers(&self) -> bool {
        !self.timers.is_empty()
    }

    pub fn take_timer(&mut self, id: TimerId) -> Option<TimerEntry> {
        self.timers.remove(&id)
    }

    pub fn reinsert_timer(&mut self, id: TimerId, entry: TimerEntry) {
        self.timers.insert(id, entry);
    }
}

/// Spawns a queued [`AsyncCommand`] onto the thread-local `compio` runtime.
pub fn spawn_command(
    io_rt: &compio::runtime::Runtime,
    cmd: AsyncCommand,
    queue: &Rc<CompletionQueue>,
) {
    queue.mark_spawned();
    let queue = Rc::clone(queue);
    match cmd {
        AsyncCommand::Sleep { id, duration } => {
            io_rt
                .spawn(async move {
                    if !duration.is_zero() {
                        compio::time::sleep(duration).await;
                    }
                    queue.push(CompletionEvent::FireTimer { id });
                })
                .detach();
        }
        AsyncCommand::SettlePromiseAfter {
            id,
            duration,
            outcome,
        } => {
            io_rt
                .spawn(async move {
                    if !duration.is_zero() {
                        compio::time::sleep(duration).await;
                    }
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::ReadFile { id, path } => {
            io_rt
                .spawn(async move {
                    let outcome = compio::fs::read(&path)
                        .await
                        .map(HostValue::Bytes)
                        .map_err(|err| format!("failed to read '{}': {err}", path.display()));
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::ReadTextFile { id, path } => {
            io_rt
                .spawn(async move {
                    let outcome = match compio::fs::read(&path).await {
                        Ok(bytes) => String::from_utf8(bytes).map(HostValue::Str).map_err(|err| {
                            format!("failed to decode UTF-8 in '{}': {err}", path.display())
                        }),
                        Err(err) => Err(format!("failed to read '{}': {err}", path.display())),
                    };
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::WriteFile { id, path, data } => {
            io_rt
                .spawn(async move {
                    let outcome = compio::fs::write(&path, data)
                        .await
                        .0
                        .map(|()| HostValue::Undefined)
                        .map_err(|err| format!("failed to write '{}': {err}", path.display()));
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
        AsyncCommand::Stat { id, path } => {
            io_rt
                .spawn(async move {
                    let outcome = compio::fs::metadata(&path)
                        .await
                        .map(|meta| {
                            HostValue::Object(vec![
                                ("size".to_string(), HostValue::Num(meta.len() as f64)),
                                ("isFile".to_string(), HostValue::Bool(meta.is_file())),
                                ("isDir".to_string(), HostValue::Bool(meta.is_dir())),
                                ("isSymlink".to_string(), HostValue::Bool(meta.is_symlink())),
                            ])
                        })
                        .map_err(|err| format!("failed to stat '{}': {err}", path.display()));
                    queue.push(CompletionEvent::SettlePromise { id, outcome });
                })
                .detach();
        }
    }
}

/// Schedules a timer on the current runtime's event loop.
pub fn schedule_timer(
    ctx: &mut Ctx,
    callback: Value,
    args: Vec<Value>,
    delay: Duration,
    repeat: Option<Duration>,
) -> TimerId {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.schedule_timer(callback, args, delay, repeat)
}

/// Cancels a pending timer if active. Unknown IDs are safe no-ops returning `false`.
pub fn cancel_timer(ctx: &mut Ctx, id: TimerId) -> bool {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.cancel_timer(id)
}

/// Creates a new deferred JS `Promise` registered in the runtime's [`PromiseTable`].
pub fn create_deferred(ctx: &mut Ctx) -> Result<(PromiseId, Value), Value> {
    let factory = ctx
        .op_state()
        .get::<PromiseTable>()
        .expect("PromiseTable must be installed in Runtime")
        .factory()
        .clone();

    let tuple = ctx.invoke(factory, Value::Undefined, &[])?;
    let promise = ctx.member_get_index(&tuple, 0)?;
    let resolve = ctx.member_get_index(&tuple, 1)?;
    let reject = ctx.member_get_index(&tuple, 2)?;

    let table = ctx
        .op_state()
        .get_mut::<PromiseTable>()
        .expect("PromiseTable must be installed in Runtime");
    let id = table.insert(resolve, reject);
    Ok((id, promise))
}

/// Schedules a host-backed Promise to settle after `duration` on the `compio` loop.
pub fn settle_promise_after(
    ctx: &mut Ctx,
    id: PromiseId,
    duration: Duration,
    outcome: Result<HostValue, String>,
) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::SettlePromiseAfter {
        id,
        duration,
        outcome,
    });
}

/// Queues an async binary file read on `compio::fs`.
pub fn spawn_read_file(ctx: &mut Ctx, id: PromiseId, path: PathBuf) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::ReadFile { id, path });
}

/// Queues an async UTF-8 text file read on `compio::fs`.
pub fn spawn_read_text_file(ctx: &mut Ctx, id: PromiseId, path: PathBuf) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::ReadTextFile { id, path });
}

/// Queues an async file write on `compio::fs`, transferring ownership of `data`.
pub fn spawn_write_file(ctx: &mut Ctx, id: PromiseId, path: PathBuf, data: Vec<u8>) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::WriteFile { id, path, data });
}

/// Queues an async file metadata query on `compio::fs`.
pub fn spawn_stat(ctx: &mut Ctx, id: PromiseId, path: PathBuf) {
    let state = ctx
        .op_state()
        .get_mut::<EventLoopState>()
        .expect("EventLoopState must be installed in Runtime");
    state.queue_command(AsyncCommand::Stat { id, path });
}

/// Converts a `Send`-safe [`HostValue`] into a JS [`Value`] on the isolate thread.
pub fn host_value_to_js(ctx: &mut Ctx, value: HostValue) -> Result<Value, Value> {
    match value {
        HostValue::Undefined => Ok(Value::Undefined),
        HostValue::Null => Ok(Value::Null),
        HostValue::Bool(b) => Ok(Value::Bool(b)),
        HostValue::Num(n) => Ok(Value::Num(n)),
        HostValue::Str(s) => Ok(Value::Str(s.into())),
        HostValue::Bytes(bytes) => ctx.make_uint8array(&bytes),
        HostValue::Object(fields) => {
            let obj = Value::Obj(ctx.new_object());
            for (key, field_val) in fields {
                let js_val = host_value_to_js(ctx, field_val)?;
                ctx.member_set(&obj, &key, js_val)?;
            }
            Ok(obj)
        }
    }
}
