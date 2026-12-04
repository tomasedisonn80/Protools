//! Cooperative priority at the Workspace indexer's existing checkpoints.
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Default)]
pub(crate) struct IndexPriority(Arc<Gate>);

#[derive(Default)]
struct Gate {
    priority_copy: Mutex<bool>,
    changed: Condvar,
    #[cfg(test)]
    observer: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl IndexPriority {
    fn lock(&self) -> MutexGuard<'_, bool> {
        self.0.priority_copy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn set_active(&self, active: bool) {
        let mut current = self.lock();
        if *current != active {
            *current = active;
            self.0.changed.notify_all();
        }
    }

    pub(crate) fn wake(&self) {
        let _lock = self.lock();
        self.0.changed.notify_all();
    }

    /// Return true when the index scan has been canceled. A waiting index retains its current
    /// traversal and buffered metadata until the priority copy leaves the active queue.
    pub(crate) fn checkpoint(&self, canceled: &AtomicBool, waiting: &AtomicBool, ctx: &egui::Context) -> bool {
        #[cfg(test)]
        {
            let observe = self.0.observer.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(observe) = observe {
                observe();
            }
        }

        let active = self.lock();
        if !*active || canceled.load(Ordering::Relaxed) {
            return canceled.load(Ordering::Relaxed);
        }
        drop(active);
        waiting.store(true, Ordering::Relaxed);
        ctx.request_repaint();
        let active =
            self.0.changed.wait_while(self.lock(), |active| *active && !canceled.load(Ordering::Relaxed)).unwrap_or_else(PoisonError::into_inner);
        drop(active);
        waiting.store(false, Ordering::Relaxed);
        ctx.request_repaint();
        canceled.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn observe(&self, observer: impl Fn() + Send + Sync + 'static) {
        *self.0.observer.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(observer));
    }
}
