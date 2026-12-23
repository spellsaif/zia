//! Unified Memory-Pressure Governor tracking per-isolate heap telemetry and active I/O buffers.

use lumen::embed::Ctx;

/// Current memory pressure classification for a single isolate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressureLevel {
    Normal,
    Elevated,
    Critical,
}

/// Configurable byte thresholds for a [`MemoryGovernor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryBudget {
    /// Threshold at which pressure becomes [`PressureLevel::Elevated`] and caches shrink.
    pub soft_limit_bytes: usize,
    /// Threshold at which pressure becomes [`PressureLevel::Critical`] and reclamation runs.
    pub hard_limit_bytes: usize,
    /// Base cache budget when memory pressure is [`PressureLevel::Normal`].
    pub base_cache_bytes: usize,
}

impl Default for MemoryBudget {
    fn default() -> Self {
        Self {
            soft_limit_bytes: 64 * 1024 * 1024,
            hard_limit_bytes: 128 * 1024 * 1024,
            base_cache_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Point-in-time telemetry snapshot for one runtime isolate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemorySnapshot {
    pub live_objects: u64,
    pub array_buffer_bytes: usize,
    pub io_buffer_bytes: usize,
    pub total_tracked_bytes: usize,
    pub pressure: PressureLevel,
    pub cache_budget_bytes: usize,
    pub reclaim_runs: u64,
    pub last_reclaimed_objects: u64,
}

/// Tracks per-isolate memory pressure and active I/O buffer allocations.
#[derive(Debug, Clone)]
pub struct MemoryGovernor {
    budget: MemoryBudget,
    io_buffer_bytes: usize,
    reclaim_runs: u64,
    last_reclaimed_objects: u64,
}

impl Default for MemoryGovernor {
    fn default() -> Self {
        Self::new(MemoryBudget::default())
    }
}

impl MemoryGovernor {
    pub fn new(budget: MemoryBudget) -> Self {
        Self {
            budget,
            io_buffer_bytes: 0,
            reclaim_runs: 0,
            last_reclaimed_objects: 0,
        }
    }

    pub fn budget(&self) -> MemoryBudget {
        self.budget
    }

    pub fn io_buffer_bytes(&self) -> usize {
        self.io_buffer_bytes
    }

    pub fn track_io_alloc(&mut self, bytes: usize) {
        self.io_buffer_bytes = self.io_buffer_bytes.saturating_add(bytes);
    }

    pub fn release_io_alloc(&mut self, bytes: usize) {
        self.io_buffer_bytes = self.io_buffer_bytes.saturating_sub(bytes);
    }

    pub fn pressure_for_bytes(&self, tracked_bytes: usize) -> PressureLevel {
        if tracked_bytes >= self.budget.hard_limit_bytes {
            PressureLevel::Critical
        } else if tracked_bytes >= self.budget.soft_limit_bytes {
            PressureLevel::Elevated
        } else {
            PressureLevel::Normal
        }
    }

    pub fn cache_budget_for(&self, pressure: PressureLevel) -> usize {
        match pressure {
            PressureLevel::Normal => self.budget.base_cache_bytes,
            PressureLevel::Elevated => self.budget.base_cache_bytes / 2,
            PressureLevel::Critical => 0,
        }
    }

    pub fn snapshot(&self, ctx: &Ctx) -> MemorySnapshot {
        let live_objects = ctx.live_object_count().max(0) as u64;
        let array_buffer_bytes = ctx.array_buffer_storage_bytes();
        let total_tracked_bytes = array_buffer_bytes.saturating_add(self.io_buffer_bytes);
        let pressure = self.pressure_for_bytes(total_tracked_bytes);
        let cache_budget_bytes = self.cache_budget_for(pressure);

        MemorySnapshot {
            live_objects,
            array_buffer_bytes,
            io_buffer_bytes: self.io_buffer_bytes,
            total_tracked_bytes,
            pressure,
            cache_budget_bytes,
            reclaim_runs: self.reclaim_runs,
            last_reclaimed_objects: self.last_reclaimed_objects,
        }
    }

    /// Evaluates pressure and invokes `lumen`'s host reclamation hook when at or above
    /// `soft_limit_bytes`.
    pub fn evaluate_and_reclaim(&mut self, ctx: &mut Ctx) -> MemorySnapshot {
        let initial = self.snapshot(ctx);
        if matches!(
            initial.pressure,
            PressureLevel::Elevated | PressureLevel::Critical
        ) {
            let reclaimed = ctx.collect_garbage_for_host().max(0) as u64;
            self.reclaim_runs += 1;
            self.last_reclaimed_objects = reclaimed;
        }
        self.snapshot(ctx)
    }
}
