use alloc::string::String;
use alloc::vec::Vec;

pub type TaskId = u64;

const NICE_MIN: i8 = -20;
const NICE_MAX: i8 = 19;
pub const MAX_TASKS: usize = 64;
const NICE_0_WEIGHT: u64 = 1024;
const TARGET_LATENCY_NS: u64 = 6_000_000;
const MIN_GRANULARITY_NS: u64 = 1_000_000;
const WAKEUP_GRANULARITY_NS: u64 = 1_000_000;

const NICE_WEIGHTS: [u32; 40] = [
    88761, 71755, 56483, 46273, 36291, 29154, 23254, 18705, 14949, 11916, 9548, 7620, 6100, 4904,
    3906, 3121, 2501, 1991, 1586, 1277, 1024, 820, 655, 526, 423, 335, 272, 215, 172, 137, 110, 87,
    70, 56, 45, 36, 29, 23, 18, 15,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Ready,
    Running,
    Blocked,
    Terminated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerError {
    InvalidNice,
    TooManyTasks,
    TaskIdExhausted,
    UnknownTask,
    InvalidState,
    NoCurrentTask,
    SchedulerNotInitialized,
    OutOfMemory,
}

struct Task {
    id: TaskId,
    name: String,
    state: TaskState,
    nice: i8,
    weight: u32,
    vruntime: u64,
    runtime_ns: u64,
}

/// Single-core fair-scheduling policy; CPU context switching is deliberately separate.
pub struct Scheduler {
    tasks: Vec<Task>,
    current: Option<TaskId>,
    next_id: TaskId,
    min_vruntime: u64,
    current_slice_ns: u64,
    current_slice_used_ns: u64,
}

impl Scheduler {
    pub const fn new() -> Self {
        Self {
            tasks: Vec::new(),
            current: None,
            next_id: 1,
            min_vruntime: 0,
            current_slice_ns: 0,
            current_slice_used_ns: 0,
        }
    }

    pub fn spawn(&mut self, name: &str, nice: i8) -> Result<TaskId, SchedulerError> {
        if !(NICE_MIN..=NICE_MAX).contains(&nice) {
            return Err(SchedulerError::InvalidNice);
        }
        if self.tasks.len() == MAX_TASKS {
            return Err(SchedulerError::TooManyTasks);
        }

        let mut task_name = String::new();
        task_name
            .try_reserve(name.len())
            .map_err(|_| SchedulerError::OutOfMemory)?;
        task_name.push_str(name);
        self.tasks
            .try_reserve(1)
            .map_err(|_| SchedulerError::OutOfMemory)?;

        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(SchedulerError::TaskIdExhausted)?;
        self.tasks.push(Task {
            id,
            name: task_name,
            state: TaskState::Ready,
            nice,
            weight: weight_for_nice(nice),
            vruntime: self.min_vruntime,
            runtime_ns: 0,
        });
        Ok(id)
    }

    /// 当前调度器里的全部任务快照：(id, name, state, nice, runtime_ns, vruntime)。
    pub fn snapshot(&self) -> Vec<(TaskId, String, TaskState, i8, u64, u64)> {
        self.tasks
            .iter()
            .map(|task| {
                (
                    task.id,
                    task.name.clone(),
                    task.state,
                    task.nice,
                    task.runtime_ns,
                    task.vruntime,
                )
            })
            .collect()
    }

    pub fn current(&self) -> Option<TaskId> {
        self.current
    }

    pub fn state(&self, id: TaskId) -> Result<TaskState, SchedulerError> {
        Ok(self.task(id)?.state)
    }

    pub fn name(&self, id: TaskId) -> Result<&str, SchedulerError> {
        Ok(self.task(id)?.name.as_str())
    }

    pub fn nice(&self, id: TaskId) -> Result<i8, SchedulerError> {
        Ok(self.task(id)?.nice)
    }

    pub fn runtime_ns(&self, id: TaskId) -> Result<u64, SchedulerError> {
        Ok(self.task(id)?.runtime_ns)
    }

    pub fn vruntime(&self, id: TaskId) -> Result<u64, SchedulerError> {
        Ok(self.task(id)?.vruntime)
    }

    pub fn set_nice(&mut self, id: TaskId, nice: i8) -> Result<(), SchedulerError> {
        if !(NICE_MIN..=NICE_MAX).contains(&nice) {
            return Err(SchedulerError::InvalidNice);
        }
        let task = self.task_mut(id)?;
        task.nice = nice;
        task.weight = weight_for_nice(nice);
        Ok(())
    }

    pub fn schedule(&mut self) -> Option<TaskId> {
        if let Some(current) = self.current.take() {
            if let Ok(task) = self.task_mut(current) {
                if task.state == TaskState::Running {
                    task.state = TaskState::Ready;
                }
            }
        }

        let next = self
            .tasks
            .iter()
            .filter(|task| task.state == TaskState::Ready)
            .min_by_key(|task| (task.vruntime, task.id))
            .map(|task| task.id)?;

        let next_slice = self.time_slice_ns(next).ok()?;
        if let Ok(task) = self.task_mut(next) {
            task.state = TaskState::Running;
        }
        self.current = Some(next);
        self.current_slice_ns = next_slice;
        self.current_slice_used_ns = 0;
        self.update_min_vruntime();
        Some(next)
    }

    /// Accounts elapsed execution and reports when the caller should reschedule.
    pub fn timer_tick(&mut self, elapsed_ns: u64) -> bool {
        let Some(current) = self.current else {
            return false;
        };
        if elapsed_ns == 0 {
            return false;
        }

        let Some(task) = self.tasks.iter_mut().find(|task| task.id == current) else {
            self.current = None;
            return false;
        };
        task.runtime_ns = task.runtime_ns.saturating_add(elapsed_ns);
        let weighted_delta =
            (u128::from(elapsed_ns) * u128::from(NICE_0_WEIGHT)) / u128::from(task.weight);
        task.vruntime = task
            .vruntime
            .saturating_add(weighted_delta.min(u128::from(u64::MAX)) as u64);

        self.current_slice_used_ns = self.current_slice_used_ns.saturating_add(elapsed_ns);
        self.update_min_vruntime();
        self.current_slice_used_ns >= self.current_slice_ns
    }

    pub fn should_preempt_for_wakeup(&self, waking: TaskId) -> Result<bool, SchedulerError> {
        let current = self.current.ok_or(SchedulerError::NoCurrentTask)?;
        let waking_task = self.task(waking)?;
        if waking_task.state != TaskState::Ready {
            return Err(SchedulerError::InvalidState);
        }
        let current_task = self.task(current)?;
        Ok(waking_task.vruntime.saturating_add(WAKEUP_GRANULARITY_NS) < current_task.vruntime)
    }

    pub fn yield_current(&mut self) -> Result<Option<TaskId>, SchedulerError> {
        self.timer_tick(MIN_GRANULARITY_NS);
        self.make_current_ready()?;
        Ok(self.schedule())
    }

    pub fn mark_current_blocked(&mut self) -> Result<TaskId, SchedulerError> {
        let current = self.current.ok_or(SchedulerError::NoCurrentTask)?;
        self.task_mut(current)?.state = TaskState::Blocked;
        Ok(current)
    }

    pub fn block_current(&mut self) -> Result<Option<TaskId>, SchedulerError> {
        let current = self.current.take().ok_or(SchedulerError::NoCurrentTask)?;
        self.task_mut(current)?.state = TaskState::Blocked;
        self.schedule();
        Ok(self.current)
    }

    pub fn wake(&mut self, id: TaskId) -> Result<(), SchedulerError> {
        let min_vruntime = self.min_vruntime;
        let task = self.task_mut(id)?;
        if task.state != TaskState::Blocked {
            return Err(SchedulerError::InvalidState);
        }
        task.vruntime = task.vruntime.max(min_vruntime);
        task.state = TaskState::Ready;
        Ok(())
    }

    pub fn terminate_current(&mut self) -> Result<Option<TaskId>, SchedulerError> {
        self.mark_current_terminated()?;
        self.current = None;
        self.schedule();
        Ok(self.current)
    }

    /// 按 id 结束任务（任务管理器用）：状态置 Terminated；若是当前任务则清空 current。
    pub fn terminate(&mut self, id: TaskId) -> Result<(), SchedulerError> {
        let mut found = false;
        for task in self.tasks.iter_mut() {
            if task.id == id {
                task.state = TaskState::Terminated;
                found = true;
            }
        }
        if !found {
            return Err(SchedulerError::UnknownTask);
        }
        if self.current == Some(id) {
            self.current = None;
            self.current_slice_ns = 0;
            self.current_slice_used_ns = 0;
        }
        Ok(())
    }

    pub fn mark_current_terminated(&mut self) -> Result<TaskId, SchedulerError> {
        let current = self.current.ok_or(SchedulerError::NoCurrentTask)?;
        self.task_mut(current)?.state = TaskState::Terminated;
        Ok(current)
    }

    pub fn reap_terminated(&mut self, id: TaskId) -> Result<(), SchedulerError> {
        if self.current == Some(id) || self.task(id)?.state != TaskState::Terminated {
            return Err(SchedulerError::InvalidState);
        }
        let index = self
            .tasks
            .iter()
            .position(|task| task.id == id)
            .ok_or(SchedulerError::UnknownTask)?;
        self.tasks.remove(index);
        Ok(())
    }

    pub fn runnable_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| matches!(task.state, TaskState::Ready | TaskState::Running))
            .count()
    }

    fn time_slice_ns(&self, id: TaskId) -> Result<u64, SchedulerError> {
        let task = self.task(id)?;
        let mut runnable_count = 0usize;
        let mut total_weight = 0u64;
        for candidate in &self.tasks {
            if matches!(candidate.state, TaskState::Ready | TaskState::Running) {
                runnable_count += 1;
                total_weight += u64::from(candidate.weight);
            }
        }
        if runnable_count == 0 || total_weight == 0 {
            return Err(SchedulerError::InvalidState);
        }

        let period_ns = TARGET_LATENCY_NS
            .max(MIN_GRANULARITY_NS.saturating_mul(runnable_count as u64));
        let slice =
            (u128::from(period_ns) * u128::from(task.weight) / u128::from(total_weight)) as u64;
        Ok(slice.max(MIN_GRANULARITY_NS))
    }

    fn make_current_ready(&mut self) -> Result<TaskId, SchedulerError> {
        let current = self.current.take().ok_or(SchedulerError::NoCurrentTask)?;
        self.task_mut(current)?.state = TaskState::Ready;
        Ok(current)
    }

    fn update_min_vruntime(&mut self) {
        if let Some(minimum) = self
            .tasks
            .iter()
            .filter(|task| matches!(task.state, TaskState::Ready | TaskState::Running))
            .map(|task| task.vruntime)
            .min()
        {
            self.min_vruntime = self.min_vruntime.max(minimum);
        }
    }

    fn task(&self, id: TaskId) -> Result<&Task, SchedulerError> {
        self.tasks
            .iter()
            .find(|task| task.id == id)
            .ok_or(SchedulerError::UnknownTask)
    }

    fn task_mut(&mut self, id: TaskId) -> Result<&mut Task, SchedulerError> {
        self.tasks
            .iter_mut()
            .find(|task| task.id == id)
            .ok_or(SchedulerError::UnknownTask)
    }
}

fn weight_for_nice(nice: i8) -> u32 {
    NICE_WEIGHTS[usize::from((nice - NICE_MIN) as u8)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_lowest_vruntime_and_accounts_nice_weight() {
        let mut scheduler = Scheduler::new();
        let normal = scheduler.spawn("normal", 0).unwrap();
        let low_priority = scheduler.spawn("low", 5).unwrap();

        assert_eq!(scheduler.schedule(), Some(normal));
        assert!(!scheduler.timer_tick(1_000_000));
        assert_eq!(scheduler.schedule(), Some(low_priority));
        scheduler.timer_tick(1_000_000);

        assert!(scheduler.vruntime(low_priority).unwrap() > scheduler.vruntime(normal).unwrap());
        assert_eq!(scheduler.runtime_ns(normal).unwrap(), 1_000_000);
        assert_eq!(scheduler.runtime_ns(low_priority).unwrap(), 1_000_000);
    }

    #[test]
    fn block_wake_and_terminate_update_runnable_state() {
        let mut scheduler = Scheduler::new();
        let first = scheduler.spawn("first", 0).unwrap();
        let second = scheduler.spawn("second", 0).unwrap();

        assert_eq!(scheduler.schedule(), Some(first));
        assert_eq!(scheduler.block_current().unwrap(), Some(second));
        assert_eq!(scheduler.state(first), Ok(TaskState::Blocked));
        assert_eq!(scheduler.runnable_count(), 1);
        scheduler.wake(first).unwrap();
        assert_eq!(scheduler.state(first), Ok(TaskState::Ready));

        assert_eq!(scheduler.terminate_current().unwrap(), Some(first));
        assert_eq!(scheduler.state(second), Ok(TaskState::Terminated));
        scheduler.reap_terminated(second).unwrap();
        assert_eq!(scheduler.state(second), Err(SchedulerError::UnknownTask));
    }

    #[test]
    fn wakeup_preemption_requires_a_significant_vruntime_lead() {
        let mut scheduler = Scheduler::new();
        let current = scheduler.spawn("current", 0).unwrap();
        let sleeper = scheduler.spawn("sleeper", 0).unwrap();
        scheduler.schedule();
        scheduler.timer_tick(3_000_000);
        scheduler.task_mut(sleeper).unwrap().state = TaskState::Blocked;

        scheduler.wake(sleeper).unwrap();
        assert!(scheduler.should_preempt_for_wakeup(sleeper).unwrap());
        assert_eq!(scheduler.current(), Some(current));
    }

    #[test]
    fn rejects_invalid_nice_and_non_blocked_wakeup() {
        let mut scheduler = Scheduler::new();
        assert_eq!(scheduler.spawn("bad", 20), Err(SchedulerError::InvalidNice));

        let task = scheduler.spawn("task", 0).unwrap();
        assert_eq!(scheduler.wake(task), Err(SchedulerError::InvalidState));
        assert_eq!(
            scheduler.set_nice(task, -21),
            Err(SchedulerError::InvalidNice)
        );
    }

    #[test]
    fn higher_weight_task_gets_a_larger_slice() {
        let mut scheduler = Scheduler::new();
        let high_weight = scheduler.spawn("interactive", -5).unwrap();
        let low_weight = scheduler.spawn("background", 5).unwrap();

        assert!(
            scheduler.time_slice_ns(high_weight).unwrap()
                > scheduler.time_slice_ns(low_weight).unwrap()
        );
    }

    #[test]
    fn yield_charges_runtime_and_selects_another_runnable_task() {
        let mut scheduler = Scheduler::new();
        let first = scheduler.spawn("first", 0).unwrap();
        let second = scheduler.spawn("second", 0).unwrap();
        assert_eq!(scheduler.schedule(), Some(first));

        assert_eq!(scheduler.yield_current().unwrap(), Some(second));
        assert_eq!(scheduler.runtime_ns(first), Ok(MIN_GRANULARITY_NS));
    }

    #[test]
    fn marking_current_blocked_defers_selection_until_context_switch() {
        let mut scheduler = Scheduler::new();
        let first = scheduler.spawn("first", 0).unwrap();
        let second = scheduler.spawn("second", 0).unwrap();
        assert_eq!(scheduler.schedule(), Some(first));

        assert_eq!(scheduler.mark_current_blocked(), Ok(first));
        assert_eq!(scheduler.current(), Some(first));
        assert_eq!(scheduler.state(first), Ok(TaskState::Blocked));
        assert_eq!(scheduler.schedule(), Some(second));
    }
}
