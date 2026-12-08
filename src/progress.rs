use serde::Serialize;
use tokio::sync::watch;

#[derive(Clone, Default, Serialize)]
pub struct Progress {
    stage: &'static str,
    received: u64,
    total: u64,
    finished_files: usize,
    total_files: usize,
    file: String,
    message: String,
}

pub type ProgressSender = watch::Sender<Progress>;

impl Progress {
    #[cfg(windows)]
    pub fn for_website(&self) -> crate::website::Snapshot<&'static str> {
        crate::website::Snapshot {
            stage: self.stage,
            received: self.received,
            total: self.total,
            finished_files: self.finished_files,
            total_files: self.total_files,
        }
    }

    pub fn stage(sender: &ProgressSender, stage: &'static str) {
        sender.send_replace(Self {
            stage,
            ..Self::default()
        });
    }

    pub fn downloading(sender: &ProgressSender, total: u64, total_files: usize) {
        Self::transfer(sender, "download", total, total_files);
    }

    pub fn transfer(sender: &ProgressSender, stage: &'static str, total: u64, total_files: usize) {
        sender.send_replace(Self {
            stage,
            total,
            total_files,
            ..Self::default()
        });
    }

    pub fn finished(sender: &ProgressSender, ok: bool, message: String) {
        sender.send_replace(Self {
            stage: if ok { "ready" } else { "error" },
            message,
            ..Self::default()
        });
    }

    pub fn received(sender: &ProgressSender, count: usize, file: &str) {
        sender.send_modify(|progress| {
            progress.received += count as u64;
            if progress.file != file {
                progress.file.clear();
                progress.file.push_str(file);
            }
        });
    }

    pub fn file_finished(sender: &ProgressSender) {
        sender.send_modify(|progress| progress.finished_files += 1);
    }
}
