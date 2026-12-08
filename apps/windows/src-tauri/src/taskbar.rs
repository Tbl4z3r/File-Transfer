use crate::{
    pc_desktop::PcDesktop,
    taskbar_progress::{Feedback, feedback},
};
use file_transfer_core::Engine;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub struct TaskbarWorker(Arc<AtomicBool>);
impl TaskbarWorker {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }
}
pub fn start(window: tauri::Window, core: Arc<Engine>, pc: PcDesktop) -> TaskbarWorker {
    let stopped = Arc::new(AtomicBool::new(false));
    let worker_stopped = stopped.clone();
    std::thread::spawn(move || {
        let mut previous = None;
        while !worker_stopped.load(Ordering::Acquire) {
            let snapshot = core.snapshot();
            let mut next = feedback(&snapshot);
            if next == Feedback::Clear
                && snapshot.session.is_some()
                && let Some(transfer) = pc.transfer().filter(|transfer| transfer.active)
            {
                let progress = transfer.progress;
                next = if matches!(progress.state.as_str(), "preparing" | "awaiting_acceptance") {
                    Feedback::Waiting
                } else {
                    let done = progress.bytes_transferred.parse::<u128>().unwrap_or(0);
                    let total = progress.size_bytes.parse::<u128>().unwrap_or(0);
                    Feedback::Progress(
                        ((done * 100).checked_div(total).unwrap_or(0).min(99)) as u64,
                    )
                };
            }
            if previous.as_ref() != Some(&next) {
                apply(&window, &next);
                previous = Some(next);
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        clear(&window);
    });
    TaskbarWorker(stopped)
}
pub fn clear(window: &tauri::Window) {
    apply(window, &Feedback::Clear);
}
fn apply(window: &tauri::Window, feedback: &Feedback) {
    #[cfg(windows)]
    {
        use tauri::window::{ProgressBarState, ProgressBarStatus};
        let (status, progress) = match feedback {
            Feedback::Clear => (ProgressBarStatus::None, None),
            Feedback::Waiting => (ProgressBarStatus::Indeterminate, None),
            Feedback::Progress(value) => (ProgressBarStatus::Normal, Some(*value)),
        };
        // Shell integration is best effort and must never interrupt a transfer.
        let _ = window.set_progress_bar(ProgressBarState {
            status: Some(status),
            progress,
        });
    }
    #[cfg(not(windows))]
    let _ = (window, feedback);
}
