use core::ops::{Deref, DerefMut};
use spin::{Mutex as SpinMutex, MutexGuard as SpinMutexGuard};

pub struct Mutex<T> {
    inner: SpinMutex<T>,
}

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Self {
            inner: SpinMutex::new(value),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        let preemption = crate::threads::PreemptionGuard::new();
        let guard = self.inner.lock();
        MutexGuard { guard, preemption }
    }

    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let preemption = crate::threads::PreemptionGuard::new();
        self.inner.try_lock().map(|guard| MutexGuard {
            guard,
            preemption,
        })
    }
}

pub struct MutexGuard<'a, T> {
    guard: SpinMutexGuard<'a, T>,
    preemption: crate::threads::PreemptionGuard,
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

