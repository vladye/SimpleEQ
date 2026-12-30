//! The part of a plugin that runs on the audio thread.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Separate buffers per channel, the way plugins want them.
pub struct Buffers {
    /// Own the memory the pointer lists refer to.
    _store: Vec<Box<[f32]>>,
    pub ins: Vec<*mut f32>,
    pub outs: Vec<*mut f32>,
    /// Channels of the main bus. Anything after them (side chains) stays silent.
    main_in: usize,
    main_out: usize,
    pub max_block: usize,
}

// SAFETY: the pointers refer to memory owned by `_store`, which moves along.
unsafe impl Send for Buffers {}

impl Buffers {
    pub fn new(ins: usize, outs: usize, main_in: usize, main_out: usize, max_block: usize) -> Self {
        let mut store: Vec<Box<[f32]>> = (0..ins + outs).map(|_| vec![0f32; max_block].into_boxed_slice()).collect();
        let mut ptrs: Vec<*mut f32> = store.iter_mut().map(|b| b.as_mut_ptr()).collect();
        let out_ptrs = ptrs.split_off(ins);
        Self {
            _store: store,
            ins: ptrs,
            outs: out_ptrs,
            main_in: main_in.min(ins),
            main_out: main_out.min(outs),
            max_block,
        }
    }

    fn fill(&mut self, block: &[f32], channels: usize) {
        let frames = block.len() / channels;
        for (c, p) in self.ins.iter().enumerate() {
            // SAFETY: every buffer holds max_block frames and `frames` is not larger.
            let dst = unsafe { std::slice::from_raw_parts_mut(*p, frames) };
            let right = 1.min(channels - 1);
            match (c, self.main_in) {
                (0, 1) => {
                    for (d, f) in dst.iter_mut().zip(block.chunks_exact(channels)) {
                        *d = (f[0] + f[right]) * 0.5;
                    }
                }
                (0 | 1, 2..) => {
                    let from = if c == 0 { 0 } else { right };
                    for (d, f) in dst.iter_mut().zip(block.chunks_exact(channels)) {
                        *d = f[from];
                    }
                }
                _ => dst.fill(0.0),
            }
        }
        for p in &self.outs {
            // SAFETY: as above.
            unsafe { std::slice::from_raw_parts_mut(*p, frames) }.fill(0.0);
        }
    }

    fn take(&self, block: &mut [f32], channels: usize) {
        let frames = block.len() / channels;
        for c in 0..channels.min(2) {
            // SAFETY: load() refuses plugins without outputs, sizes as above.
            let src = unsafe { std::slice::from_raw_parts(self.outs[c.min(self.main_out - 1)], frames) };
            for (f, s) in block.chunks_exact_mut(channels).zip(src) {
                f[c] = if s.is_finite() { *s } else { 0.0 };
            }
        }
    }
}

pub trait Unit: Send {
    fn buffers(&mut self) -> &mut Buffers;
    /// Runs the plugin on the first `frames` of the buffers. False on failure.
    fn run(&mut self, frames: usize) -> bool;
}

/// `None` once the plugin has been shut down.
pub struct Slot(Mutex<Option<Box<dyn Unit>>>);

impl Slot {
    pub fn new(unit: Box<dyn Unit>) -> Self {
        Self(Mutex::new(Some(unit)))
    }

    /// Main thread: waits until the audio thread is out of the plugin and keeps it out.
    pub fn lock(&self) -> MutexGuard<'_, Option<Box<dyn Unit>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Audio thread: leaves the sound as it is when the plugin is busy or gone.
    pub fn process(&self, buf: &mut [f32], channels: usize) {
        if channels == 0 {
            return;
        }
        let Ok(mut guard) = self.0.try_lock() else { return };
        let Some(unit) = guard.as_mut() else { return };
        let _fast = FlushDenormals::on();
        let step = unit.buffers().max_block * channels;
        for block in buf.chunks_mut(step) {
            let frames = block.len() / channels;
            if frames == 0 {
                return;
            }
            unit.buffers().fill(block, channels);
            if unit.run(frames) {
                unit.buffers().take(block, channels);
            }
        }
    }
}

/// Plugins expect the host to switch off denormal numbers: on quiet reverb tails
/// they make the processor many times slower.
struct FlushDenormals(u32);

impl FlushDenormals {
    fn on() -> Self {
        let mut old = 0u32;
        // SAFETY: reads and writes only the SSE control register; drop restores it.
        unsafe {
            std::arch::asm!("stmxcsr [{}]", in(reg) &mut old, options(nostack));
            let new = old | 0x8040;
            std::arch::asm!("ldmxcsr [{}]", in(reg) &new, options(nostack, readonly));
        }
        Self(old)
    }
}

impl Drop for FlushDenormals {
    fn drop(&mut self) {
        // SAFETY: restores the value read in `on`.
        unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &self.0, options(nostack, readonly)) };
    }
}
