//! The library on a thread of its own.
//!
//! Any look into the library may take long: macOS holds a program back until the user has answered whether it may see
//! the Documents folder, and iCloud first downloads files that it had moved away. The window never waits for that.
//! It asks for a change and gets the new state of the library when it is ready.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Instant;

use echo_core::{Entry, Library, Metadata, Recording};

type Job = Box<dyn FnOnce(&Library) -> anyhow::Result<()> + Send>;

pub struct Store {
    jobs: Sender<Job>,
    news: Receiver<News>,
    pending: Arc<AtomicUsize>,
    /// How many changes have been asked for since the library was opened.
    asked: Cell<usize>,
}

pub enum News {
    /// The library as it was on disk after so many changes.
    Contents { entries: Vec<Arc<Entry>>, meta: Metadata, changes: usize },
    /// Calls that a crash or a power cut left behind. Sent once, after the start.
    Unfinished(Vec<Recording>),
    /// The folder cannot be opened at all.
    Closed(String),
    /// One change did not work. The library is still fine.
    Failed(String),
}

impl Store {
    /// `wake` is called whenever there is news.
    pub fn open(library: Library, wake: impl Fn() + Send + 'static) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (outbox, news) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(1));
        std::thread::Builder::new()
            .name("library".into())
            .spawn({
                let pending = pending.clone();
                move || {
                    let send = |news| {
                        let _ = outbox.send(news);
                        wake();
                    };
                    let done = || {
                        pending.fetch_sub(1, Ordering::Release);
                        wake();
                    };
                    let started = Instant::now();
                    log::info!("opening the library in {}", library.root().display());
                    match library.prepare() {
                        Ok(()) => {
                            let unfinished = Recording::unfinished(&library);
                            let contents = contents(&library, 0);
                            if let News::Contents { entries, .. } = &contents {
                                log::info!(
                                    "the library is open after {:?}: {} entries",
                                    started.elapsed(),
                                    entries.len()
                                );
                            }
                            send(contents);
                            send(News::Unfinished(unfinished));
                        }
                        Err(error) => {
                            log::error!("cannot open the library after {:?}: {error:#}", started.elapsed());
                            send(News::Closed(format!("{error:#}")));
                        }
                    }
                    done();
                    let mut changes = 0;
                    while let Ok(first) = inbox.recv() {
                        // Changes that came in together are shown together.
                        let mut next = Some(first);
                        while let Some(job) = next {
                            changes += 1;
                            if let Err(error) = job(&library) {
                                log::error!("{error:#}");
                                send(News::Failed(format!("{error:#}")));
                            }
                            next = match inbox.try_recv() {
                                Ok(job) => {
                                    pending.fetch_sub(1, Ordering::Release);
                                    Some(job)
                                }
                                Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
                            };
                        }
                        send(contents(&library, changes));
                        done();
                    }
                }
            })
            .expect("the system allows one more thread");
        Self { jobs, news, pending, asked: Cell::new(0) }
    }

    /// Changes something and then reads the library again.
    pub fn change(&self, job: impl FnOnce(&Library) -> anyhow::Result<()> + Send + 'static) {
        self.pending.fetch_add(1, Ordering::Release);
        self.asked.set(self.asked.get() + 1);
        let _ = self.jobs.send(Box::new(job));
    }

    pub fn reload(&self) {
        self.change(|_| Ok(()));
    }

    pub fn news(&self) -> Option<News> {
        loop {
            match self.news.try_recv().ok()? {
                // Newer changes are already on their way, and on the screen. This would undo them for a moment.
                News::Contents { changes, .. } if changes < self.asked.get() => {}
                news => return Some(news),
            }
        }
    }

    /// Something has been asked for and is not finished yet.
    pub fn is_busy(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }
}

fn contents(library: &Library, changes: usize) -> News {
    News::Contents { entries: library.entries().into_iter().map(Arc::new).collect(), meta: library.metadata(), changes }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn library() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::at(dir.path().join("Записи"));
        (dir, library)
    }

    fn wait(store: &Store) {
        let start = Instant::now();
        while store.is_busy() {
            assert!(start.elapsed() < Duration::from_secs(20), "the library never finished");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Waits for the store to finish what it was asked for, and returns everything it has reported on the way.
    fn news(store: &Store) -> Vec<News> {
        wait(store);
        std::iter::from_fn(|| store.news()).collect()
    }

    fn folders(news: &News) -> Option<Vec<String>> {
        match news {
            News::Contents { meta, .. } => Some(meta.folders.iter().map(|folder| folder.name.clone()).collect()),
            _ => None,
        }
    }

    #[test]
    fn a_new_library_opens_empty_and_reports_once_what_a_crash_has_left() {
        let (_dir, library) = library();
        let store = Store::open(library, || {});
        let news = news(&store);
        assert!(matches!(&news[0], News::Contents { entries, changes: 0, .. } if entries.is_empty()));
        assert!(matches!(&news[1], News::Unfinished(calls) if calls.is_empty()));
        assert_eq!(news.len(), 2);
        // A second look brings the contents again, but not the calls: they are being worked on by now.
        store.reload();
        let again = self::news(&store);
        assert!(matches!(again[..], [News::Contents { changes: 1, .. }]));
    }

    /// The window shows a change before it is on disk. An older state of the library must not undo that for a moment.
    #[test]
    fn only_the_state_after_the_last_change_is_shown() {
        let (_dir, library) = library();
        let store = Store::open(library, || {});
        news(&store);
        // One change is finished, and nobody has looked yet when the next one is asked for.
        store.change(|library| library.create_folder("Первая", None).map(drop));
        wait(&store);
        store.change(|library| library.create_folder("Вторая", None).map(drop));
        let shown: Vec<Vec<String>> = news(&store).iter().filter_map(folders).collect();
        assert_eq!(shown, [["Первая", "Вторая"]], "the state with one folder is out of date");

        // Changes that come in while another one is being made are shown together, not one after another.
        store.change(|library| {
            std::thread::sleep(Duration::from_millis(100));
            library.create_folder("Третья", None).map(drop)
        });
        store.change(|library| library.create_folder("Четвёртая", None).map(drop));
        store.change(|library| library.create_folder("Пятая", None).map(drop));
        let shown: Vec<Vec<String>> = news(&store).iter().filter_map(folders).collect();
        assert!(shown.iter().all(|folders| folders.len() == 5), "{shown:?}");
        assert!(!shown.is_empty());
    }

    #[test]
    fn a_change_that_fails_is_reported_and_the_next_one_works() {
        let (_dir, library) = library();
        let store = Store::open(library, || {});
        news(&store);
        store.change(|library| library.rename("no such recording", "Новое имя").map(drop));
        store.change(|library| library.create_folder("Работа", None).map(drop));
        let news = news(&store);
        assert!(news.iter().any(|news| matches!(news, News::Failed(reason) if !reason.is_empty())));
        assert_eq!(news.iter().filter_map(folders).next_back(), Some(vec!["Работа".to_owned()]));
    }

    #[test]
    fn a_library_that_cannot_be_opened_says_why_and_goes_on_answering() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("не папка");
        std::fs::write(&file, "").unwrap();
        let store = Store::open(Library::at(file), || {});
        let first = news(&store);
        assert!(matches!(&first[..], [News::Closed(reason)] if !reason.is_empty()));
        // The window keeps asking, for example when a recording has ended. Nothing may hang or end the thread.
        store.reload();
        store.change(|library| library.create_folder("Работа", None).map(drop));
        assert!(!news(&store).is_empty());
    }

    #[test]
    fn the_window_is_woken_whenever_there_is_news() {
        let (_dir, library) = library();
        let woken = Arc::new(AtomicUsize::new(0));
        let count = woken.clone();
        let store = Store::open(library, move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        news(&store);
        let after_opening = woken.load(Ordering::Relaxed);
        assert!(after_opening >= 2, "the contents and the end of the work: {after_opening}");
        store.reload();
        news(&store);
        assert!(woken.load(Ordering::Relaxed) > after_opening);
    }
}
