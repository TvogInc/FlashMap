use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher as NotifyWatcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WatcherError {
    #[error("notify error: {0}")]
    Notify(#[from] notify::Error),
    #[error("watcher event channel disconnected")]
    ChannelDisconnected,
    #[error("watcher event timed out")]
    TimedOut,
}

pub struct LiveWatcher {
    _watcher: RecommendedWatcher,
    receiver: Receiver<Result<Event, notify::Error>>,
}

impl LiveWatcher {
    pub fn start(root: &Path) -> Result<Self, WatcherError> {
        let (sender, receiver) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(event);
        })
        .map_err(WatcherError::Notify)?;
        watcher
            .configure(Config::default())
            .map_err(WatcherError::Notify)?;
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(WatcherError::Notify)?;
        Ok(Self {
            _watcher: watcher,
            receiver,
        })
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<Vec<PathBuf>, WatcherError> {
        match self.receiver.recv_timeout(timeout) {
            Ok(Ok(event)) => Ok(event.paths.into_iter().collect()),
            Ok(Err(error)) => Err(WatcherError::Notify(error)),
            Err(RecvTimeoutError::Timeout) => Err(WatcherError::TimedOut),
            Err(RecvTimeoutError::Disconnected) => Err(WatcherError::ChannelDisconnected),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn detects_real_file_modification() -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("flashmap-watcher-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        fs::write(root.join("sample.rs"), "pub fn before() {}")?;

        let watcher = LiveWatcher::start(&root)?;
        fs::write(root.join("sample.rs"), "pub fn after() {}")?;

        let mut detected = false;
        for _ in 0..20 {
            match watcher.recv_timeout(Duration::from_millis(50)) {
                Ok(paths) if paths.iter().any(|path| path.ends_with("sample.rs")) => {
                    detected = true;
                    break;
                }
                Ok(_) => {}
                Err(WatcherError::TimedOut) => continue,
                Err(error) => return Err(Box::new(error)),
            }
        }
        fs::remove_dir_all(root)?;
        assert!(detected);
        Ok(())
    }
}
