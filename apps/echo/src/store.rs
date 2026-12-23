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
