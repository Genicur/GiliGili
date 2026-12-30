use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use app_core::{Application, accounts::Identity};
#[cfg(not(target_arch = "wasm32"))]
use app_core::RequestError;
#[cfg(not(target_arch = "wasm32"))]
use nsh_client::{Executor, Job, Queue};

pub const MAX_FIBERS: usize = 4;

pub struct WebFiberExecutor {
    app: Application,
    guest_ready: Arc<AtomicBool>,
}

impl WebFiberExecutor {
    pub fn new(app: Application) -> Self {
        Self::with_guest_ready(app, Arc::new(AtomicBool::new(true)))
    }

    pub fn with_guest_ready(app: Application, guest_ready: Arc<AtomicBool>) -> Self {
        #[cfg(target_arch = "wasm32")]
        wasm_rt::install(app.clone(), guest_ready.clone());
        Self { app, guest_ready }
    }

    pub fn set_single_flight(&self, single_flight: bool) {
        self.guest_ready.store(!single_flight, Ordering::Release);
    }

    pub fn is_single_flight(&self) -> bool {
        !self.guest_ready.load(Ordering::Acquire)
    }
}

pub(crate) fn is_guest_initialized(app: &Application) -> bool {
    let Ok(accounts) = app.accounts() else {
        return true;
    };
    if accounts.accounts().is_ok_and(|list| !list.is_empty()) {
        return true;
    }
    accounts
        .buvid(Identity::Guest)
        .ok()
        .flatten()
        .is_some_and(|buvid| buvid.stored().contains(':'))
}

#[cfg(not(target_arch = "wasm32"))]
impl Executor for WebFiberExecutor {
    fn submit(&self, _queue: Queue, job: Job) -> Result<(), RequestError> {
        job(&self.app);
        Ok(())
    }
}

#[cfg(any(target_arch = "wasm32", test))]
mod pool {
    use std::collections::VecDeque;

    use app_core::network::ReadContext;
    use nsh_client::{Job, Queue};

    pub(super) const SHADOW_STACK_BYTES: usize = 512 * 1024;
    pub(super) const ASYNCIFY_DATA_BYTES: usize = 128 * 1024;
    pub(super) const WATCH_QUEUE_CAP: usize = 12;

    #[derive(Default)]
    pub(super) struct Queues {
        playback: VecDeque<Job>,
        interactive: VecDeque<Job>,
        write: VecDeque<Job>,
        background: VecDeque<Job>,
        watch: VecDeque<Job>,
    }

    impl Queues {
        pub(super) fn push(&mut self, queue: Queue, job: Job, force: bool) -> bool {
            match queue {
                Queue::Playback => {
                    self.playback.push_back(job);
                    false
                }
                Queue::Interactive | Queue::Local => {
                    self.interactive.push_back(job);
                    false
                }
                Queue::Write => {
                    self.write.push_back(job);
                    false
                }
                Queue::Background => {
                    self.background.push_back(job);
                    false
                }
                Queue::Watch => {
                    let evicted = if force && self.watch.len() >= WATCH_QUEUE_CAP {
                        self.watch.pop_front().is_some()
                    } else {
                        false
                    };
                    self.watch.push_back(job);
                    evicted
                }
            }
        }

        pub(super) fn pop_eligible(&mut self, write_busy: bool, watch_busy: bool) -> Option<(Queue, Job)> {
            if let Some(job) = self.playback.pop_front() {
                return Some((Queue::Playback, job));
            }
            if let Some(job) = self.interactive.pop_front() {
                return Some((Queue::Interactive, job));
            }
            if !write_busy && let Some(job) = self.write.pop_front() {
                return Some((Queue::Write, job));
            }
            if let Some(job) = self.background.pop_front() {
                return Some((Queue::Background, job));
            }
            if !watch_busy && let Some(job) = self.watch.pop_front() {
                return Some((Queue::Watch, job));
            }
            None
        }

        pub(super) fn has_any(&self) -> bool {
            !self.playback.is_empty()
                || !self.interactive.is_empty()
                || !self.write.is_empty()
                || !self.background.is_empty()
                || !self.watch.is_empty()
        }

        pub(super) fn clear(&mut self) {
            self.playback.clear();
            self.interactive.clear();
            self.write.clear();
            self.background.clear();
            self.watch.clear();
        }
    }

    #[derive(Default)]
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(super) struct FiberSlot {
        pub(super) shadow_stack: Vec<u8>,
        pub(super) asyncify_data: Vec<u8>,
        pub(super) saved_context: ReadContext,
        pub(super) active: bool,
        pub(super) suspended: bool,
        pub(super) queue: Option<Queue>,
        pub(super) job: Option<Job>,
    }

    impl FiberSlot {
        pub(super) fn ensure_buffers(&mut self) {
            if self.shadow_stack.is_empty() {
                self.shadow_stack = vec![0_u8; SHADOW_STACK_BYTES];
            }
            if self.asyncify_data.is_empty() {
                self.asyncify_data = vec![0_u8; ASYNCIFY_DATA_BYTES];
            }
        }

        #[cfg(target_arch = "wasm32")]
        pub(super) fn stack_top(&mut self) -> u32 {
            self.ensure_buffers();
            let base = self.shadow_stack.as_ptr() as usize;
            let end = base.saturating_add(self.shadow_stack.len());
            let aligned = end & !15_usize;
            u32::try_from(aligned).unwrap_or(0)
        }

        #[cfg(target_arch = "wasm32")]
        pub(super) fn init_asyncify_header(&mut self) -> u32 {
            self.ensure_buffers();
            let base = self.asyncify_data.as_ptr() as usize;
            let header_ptr = base.saturating_add(7) & !7_usize;
            let offset = header_ptr.saturating_sub(base);
            let start_ptr = header_ptr.saturating_add(8);
            let end_ptr = base.saturating_add(self.asyncify_data.len()) & !7_usize;
            let Ok(start_u32) = u32::try_from(start_ptr) else {
                return 0;
            };
            let Ok(end_u32) = u32::try_from(end_ptr) else {
                return 0;
            };
            let Ok(header_u32) = u32::try_from(header_ptr) else {
                return 0;
            };
            if let Some(header) = self.asyncify_data.get_mut(offset..offset + 8) {
                header[0..4].copy_from_slice(&start_u32.to_le_bytes());
                header[4..8].copy_from_slice(&end_u32.to_le_bytes());
                header_u32
            } else {
                0
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm_rt {
    use std::{
        cell::RefCell,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    use app_core::{Application, RequestError, network::ReadContext};
    use nsh_client::{Executor, Job, Queue};

    use super::{
        MAX_FIBERS, WebFiberExecutor, is_guest_initialized,
        pool::{FiberSlot, Queues},
    };

    #[link(wasm_import_module = "giligili_host")]
    unsafe extern "C" {
        fn giligili_notify_jobs();
    }

    struct ExecutorState {
        app: Option<Application>,
        guest_ready: Arc<AtomicBool>,
        queues: Queues,
        slots: [FiberSlot; MAX_FIBERS],
        current_slot: Option<usize>,
        main_context: ReadContext,
    }

    impl Default for ExecutorState {
        fn default() -> Self {
            Self {
                app: None,
                guest_ready: Arc::new(AtomicBool::new(true)),
                queues: Queues::default(),
                slots: std::array::from_fn(|_| FiberSlot::default()),
                current_slot: None,
                main_context: ReadContext::default(),
            }
        }
    }

    thread_local! {
        static STATE: RefCell<ExecutorState> = RefCell::new(ExecutorState::default());
    }

    pub(super) fn install(app: Application, guest_ready: Arc<AtomicBool>) {
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            let any_active = state.slots.iter().any(|slot| slot.active);
            if !any_active {
                state.queues.clear();
            }
            state.app = Some(app);
            state.guest_ready = guest_ready;
        });
    }

    fn enqueue(
        app: &Application,
        guest_ready: &Arc<AtomicBool>,
        queue: Queue,
        job: Job,
        force: bool,
    ) -> bool {
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            if state.app.is_none() {
                state.app = Some(app.clone());
                state.guest_ready = guest_ready.clone();
            }
            state.queues.push(queue, job, force)
        })
    }

    impl Executor for WebFiberExecutor {
        fn submit(&self, queue: Queue, job: Job) -> Result<(), RequestError> {
            if queue == Queue::Local {
                job(&self.app);
                return Ok(());
            }
            let _ = enqueue(&self.app, &self.guest_ready, queue, job, false);
            unsafe { giligili_notify_jobs() };
            Ok(())
        }

        fn force_submit(&self, queue: Queue, job: Job) -> Result<bool, RequestError> {
            if queue == Queue::Local {
                job(&self.app);
                return Ok(false);
            }
            let evicted = enqueue(&self.app, &self.guest_ready, queue, job, true);
            unsafe { giligili_notify_jobs() };
            Ok(evicted)
        }
    }

    fn refresh_guest_ready() {
        let probe = STATE.with(|cell| {
            let state = cell.borrow();
            if state.guest_ready.load(Ordering::Acquire) {
                None
            } else {
                state
                    .app
                    .clone()
                    .map(|app| (app, state.guest_ready.clone()))
            }
        });
        if let Some((app, guest_ready)) = probe
            && is_guest_initialized(&app)
        {
            guest_ready.store(true, Ordering::Release);
        }
    }

    #[inline(never)]
    fn take_slot_run_args(idx: usize) -> Option<(Application, Job)> {
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            let app = state.app.clone()?;
            let job = state.slots.get_mut(idx)?.job.take()?;
            Some((app, job))
        })
    }

    #[inline(never)]
    fn finish_slot(idx: usize) {
        let post_check = STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            let main_ctx = std::mem::take(&mut state.main_context);
            let _ = ReadContext::swap_current(main_ctx);
            state.current_slot = None;
            let mut had_suspended = false;
            if let Some(slot) = state.slots.get_mut(idx) {
                had_suspended = slot.suspended;
                slot.active = false;
                slot.suspended = false;
                slot.queue = None;
                slot.job = None;
                slot.saved_context = ReadContext::default();
            }
            if !state.guest_ready.load(Ordering::Acquire) {
                Some((had_suspended, state.app.clone(), state.guest_ready.clone()))
            } else {
                None
            }
        });
        if let Some((had_suspended, app, guest_ready)) = post_check
            && (had_suspended || app.as_ref().is_some_and(is_guest_initialized))
        {
            guest_ready.store(true, Ordering::Release);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_count() -> u32 {
        u32::try_from(MAX_FIBERS).unwrap_or(4)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_take_next() -> i32 {
        refresh_guest_ready();
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            let active_count = state.slots.iter().filter(|slot| slot.active).count();
            let limit = if state.guest_ready.load(Ordering::Acquire) {
                MAX_FIBERS
            } else {
                1
            };
            if active_count >= limit {
                return -1;
            }
            let Some(slot_idx) = state.slots.iter().position(|slot| !slot.active) else {
                return -1;
            };
            let write_busy = state
                .slots
                .iter()
                .any(|slot| slot.active && slot.queue == Some(Queue::Write));
            let watch_busy = state
                .slots
                .iter()
                .any(|slot| slot.active && slot.queue == Some(Queue::Watch));
            let Some((queue, job)) = state.queues.pop_eligible(write_busy, watch_busy) else {
                return -1;
            };
            if let Some(slot) = state.slots.get_mut(slot_idx) {
                slot.ensure_buffers();
                slot.active = true;
                slot.suspended = false;
                slot.queue = Some(queue);
                slot.job = Some(job);
                slot.saved_context = ReadContext::default();
            } else {
                return -1;
            }
            i32::try_from(slot_idx).unwrap_or(-1)
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_stack_top(slot: u32) -> u32 {
        let Ok(idx) = usize::try_from(slot) else {
            return 0;
        };
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            state
                .slots
                .get_mut(idx)
                .map_or(0, FiberSlot::stack_top)
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_asyncify_data(slot: u32) -> u32 {
        let Ok(idx) = usize::try_from(slot) else {
            return 0;
        };
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            state
                .slots
                .get_mut(idx)
                .map_or(0, FiberSlot::init_asyncify_header)
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_prepare_enter(slot: u32) {
        let Ok(idx) = usize::try_from(slot) else {
            return;
        };
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            let Some(slot_ref) = state.slots.get_mut(idx) else {
                return;
            };
            let next_ctx = std::mem::take(&mut slot_ref.saved_context);
            let main_ctx = ReadContext::swap_current(next_ctx);
            state.main_context = main_ctx;
            state.current_slot = Some(idx);
        });
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_on_suspend(slot: u32) {
        let Ok(idx) = usize::try_from(slot) else {
            return;
        };
        STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            let main_ctx = std::mem::take(&mut state.main_context);
            let fiber_ctx = ReadContext::swap_current(main_ctx);
            if let Some(slot_ref) = state.slots.get_mut(idx) {
                slot_ref.saved_context = fiber_ctx;
                slot_ref.suspended = true;
            }
            state.current_slot = None;
        });
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_step(slot: u32) {
        let Ok(idx) = usize::try_from(slot) else {
            return;
        };
        let Some((app, job)) = take_slot_run_args(idx) else {
            return;
        };
        job(&app);
        finish_slot(idx);
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_current_slot() -> i32 {
        STATE.with(|cell| {
            cell.borrow()
                .current_slot
                .and_then(|idx| i32::try_from(idx).ok())
                .unwrap_or(-1)
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn giligili_fiber_has_pending() -> u32 {
        STATE.with(|cell| u32::from(cell.borrow().queues.has_any()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use nsh_client::Queue;

    use super::{
        pool::{ASYNCIFY_DATA_BYTES, FiberSlot, Queues, SHADOW_STACK_BYTES, WATCH_QUEUE_CAP},
    };

    fn noop_job() -> nsh_client::Job {
        Box::new(|_| {})
    }

    #[test]
    fn priority_queue_orders_foreground_and_respects_serial_writes() {
        let mut q = Queues::default();
        assert!(!q.push(Queue::Watch, noop_job(), false));
        assert!(!q.push(Queue::Background, noop_job(), false));
        assert!(!q.push(Queue::Write, noop_job(), false));
        assert!(!q.push(Queue::Interactive, noop_job(), false));
        assert!(!q.push(Queue::Playback, noop_job(), false));

        assert_eq!(q.pop_eligible(false, false).unwrap().0, Queue::Playback);
        assert_eq!(q.pop_eligible(false, false).unwrap().0, Queue::Interactive);
        assert_eq!(q.pop_eligible(true, false).unwrap().0, Queue::Background);
        assert!(q.pop_eligible(true, true).is_none());
        assert_eq!(q.pop_eligible(false, true).unwrap().0, Queue::Write);
        assert_eq!(q.pop_eligible(false, false).unwrap().0, Queue::Watch);
        assert!(!q.has_any());
    }

    #[test]
    fn watch_queue_evicts_oldest_on_force_submit_when_full() {
        let mut q = Queues::default();
        let counter = Arc::new(AtomicUsize::new(0));
        for i in 0..WATCH_QUEUE_CAP {
            let c = counter.clone();
            assert!(!q.push(
                Queue::Watch,
                Box::new(move |_| {
                    c.store(i, Ordering::Relaxed);
                }),
                true
            ));
        }
        assert!(q.push(Queue::Watch, noop_job(), true));
        assert!(q.has_any());
        q.clear();
        assert!(!q.has_any());
    }

    #[test]
    fn fiber_slot_buffers_allocate_expected_sizes() {
        let mut slot = FiberSlot::default();
        slot.ensure_buffers();
        assert_eq!(slot.shadow_stack.len(), SHADOW_STACK_BYTES);
        assert_eq!(slot.asyncify_data.len(), ASYNCIFY_DATA_BYTES);
        let base = slot.shadow_stack.as_ptr() as usize;
        let end = base + slot.shadow_stack.len();
        let aligned = end & !15;
        assert_eq!(aligned % 16, 0);
        assert!(aligned >= base && aligned <= end);
    }
}
