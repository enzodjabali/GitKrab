use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use super::Settings;

#[derive(Default)]
struct Queue {
    pending: Option<Settings>,
    requested: u64,
    written: u64,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, queue: MutexGuard<'a, Queue>) -> MutexGuard<'a, Queue> {
        self.changed
            .wait(queue)
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> Option<(u64, Settings)> {
        let mut queue = self.queue();
        loop {
            if let Some(settings) = queue.pending.take() {
                return Some((queue.requested, settings));
            }
            if queue.closed {
                return None;
            }
            queue = self.wait(queue);
        }
    }

    fn finish(&self, generation: u64) {
        self.queue().written = generation;
        self.changed.notify_all();
    }
}

pub struct SettingsWriter {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl SettingsWriter {
    pub fn start(
        mut save: impl FnMut(&Settings) -> std::io::Result<()> + Send + 'static,
        mut report: impl FnMut(std::io::Result<()>) + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                while let Some((generation, settings)) = shared.next() {
                    report(save(&settings));
                    shared.finish(generation);
                }
            })
        };
        Self {
            shared,
            worker: Some(worker),
        }
    }

    pub fn save(&self, settings: Settings) {
        let mut queue = self.shared.queue();
        queue.pending = Some(settings);
        queue.requested += 1;
        drop(queue);
        self.shared.changed.notify_all();
    }

    pub fn flush(&self) {
        let mut queue = self.shared.queue();
        let requested = queue.requested;
        while queue.written < requested {
            queue = self.shared.wait(queue);
        }
    }
}

impl Drop for SettingsWriter {
    fn drop(&mut self) {
        self.shared.queue().closed = true;
        self.shared.changed.notify_all();
        if let Some(worker) = self.worker.take() {
            worker.join().ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn marked(marker: u32) -> Settings {
        let mut settings = Settings::default();
        settings.preferences.auto_fetch_minutes = marker;
        settings
    }

    fn marker(settings: &Settings) -> u32 {
        settings.preferences.auto_fetch_minutes
    }

    fn recorder() -> Arc<Mutex<Vec<u32>>> {
        Arc::new(Mutex::new(Vec::new()))
    }

    #[test]
    fn replaces_the_settings_waiting_behind_a_slow_write_with_the_latest() {
        let written = recorder();
        let recorded = written.clone();
        let (started_sender, started) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let writer = SettingsWriter::start(
            move |settings| {
                started_sender.send(()).ok();
                released.recv().ok();
                recorded.lock().unwrap().push(marker(settings));
                Ok(())
            },
            |_| {},
        );

        writer.save(marked(1));
        started.recv().unwrap();
        for burst in 2..=5 {
            writer.save(marked(burst));
        }
        drop(release);
        writer.flush();

        assert_eq!(*written.lock().unwrap(), vec![1, 5]);
    }

    #[test]
    fn flushing_waits_until_the_last_settings_are_on_disk() {
        let directory =
            std::env::temp_dir().join(format!("gitkrab-settings-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let path = directory.join("settings.json");
        let target = path.clone();
        let writer = SettingsWriter::start(move |settings| settings.save(&target), |_| {});

        for change in 1..=20 {
            writer.save(marked(change));
        }
        writer.flush();
        let (loaded, problem) = Settings::load(&path);
        let leftover = path.with_extension("json.tmp").exists();
        std::fs::remove_dir_all(&directory).unwrap();

        assert_eq!(problem, None);
        assert_eq!(marker(&loaded), 20);
        assert!(!leftover);
    }

    #[test]
    fn reports_every_outcome_in_the_order_of_the_writes() {
        let outcomes = recorder();
        let reported = outcomes.clone();
        let writer = SettingsWriter::start(
            |settings| match marker(settings) {
                2 => Err(std::io::Error::other("disk full")),
                _ => Ok(()),
            },
            move |outcome| reported.lock().unwrap().push(u32::from(outcome.is_ok())),
        );

        for change in 1..=3 {
            writer.save(marked(change));
            writer.flush();
        }

        assert_eq!(*outcomes.lock().unwrap(), vec![1, 0, 1]);
    }

    #[test]
    fn closing_the_writer_still_writes_the_pending_settings() {
        let written = recorder();
        let recorded = written.clone();
        let writer = SettingsWriter::start(
            move |settings| {
                recorded.lock().unwrap().push(marker(settings));
                Ok(())
            },
            |_| {},
        );

        writer.save(marked(7));
        drop(writer);

        assert_eq!(*written.lock().unwrap(), vec![7]);
    }

    #[test]
    fn flushing_without_changes_returns_at_once() {
        let writer = SettingsWriter::start(|_| Ok(()), |_| {});

        writer.flush();
    }
}
