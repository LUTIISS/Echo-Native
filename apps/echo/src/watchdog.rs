//! Notices when the window stops answering and writes down what it was doing. A frozen window cannot tell itself.

use std::sync::Mutex;
use std::time::{Duration, Instant};

static BUSY: Mutex<Option<(Instant, &str)>> = Mutex::new(None);

/// Marks work on the interface thread. The mark goes away with the returned value.
pub struct Busy(Option<(Instant, &'static str)>);

pub fn busy(with: &'static str) -> Busy {
    let mut busy = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // Work inside other work: the inner name is the more exact one, and the outer one comes back afterwards.
    Busy(busy.replace((Instant::now(), with)))
}

impl Drop for Busy {
    fn drop(&mut self) {
        *BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = self.0;
    }
}

pub fn start() {
    const LIMIT: Duration = Duration::from_secs(2);
    std::thread::spawn(|| {
        let mut reported = None;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let busy = *BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((since, with)) = busy
                && since.elapsed() > LIMIT
                && reported != Some(since)
            {
                reported = Some(since);
                log::error!("the window has been frozen for {:?}, busy with: {with}", since.elapsed());
            }
        }
    });
}
