//! Writes down what the ears have heard, the most important first.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::ear::{Job, Kind, RATE};
use super::{Event, Names, Recognizer};
use crate::model::{Segment, Speaker, new_id};
use crate::transcribe::{is_bleed, is_hallucination};

/// Phrases that pile up are read together, as many as fit into one look of the model. It takes the same time for a
/// single word as for half a minute, so a slow computer falls behind but does not get lost.
const LOOK: usize = 28 * RATE as usize;
/// A draft that takes longer comes too late to be of use.
const SLOW: Duration = Duration::from_millis(1200);
/// The computer may only have been busy with something else for a while.
const TRY_AGAIN: Duration = Duration::from_secs(30);

pub(crate) fn write_down(
    recognizer: Box<dyn Recognizer>,
    language: Option<String>,
    names: &Names,
    inbox: &Receiver<Job>,
    is_over: &AtomicBool,
    send: &dyn Fn(Event),
) -> Result<()> {
    let mut scribe = Scribe::new(recognizer, language, send);
    loop {
        if !scribe.has_work() {
            // Ends together with the ears.
            let Ok(job) = inbox.recv() else { return Ok(()) };
            scribe.sort_in(job);
        }
        while let Ok(job) = inbox.try_recv() {
            scribe.sort_in(job);
        }
        if is_over.load(Ordering::Relaxed) {
            // Nobody waits for the rest any more, and the exact transcript needs the computer.
            return Ok(());
        }
        if let Some(names) = names.take() {
            scribe.recognizer.expect(&names)?;
        }
        scribe.report_delay();
        scribe.work()?;
        scribe.report_delay();
    }
}

struct Scribe<'a> {
    recognizer: Box<dyn Recognizer>,
    language: Language,
    /// Phrases that have ended, in the order in which they will be written down.
    finished: VecDeque<Job>,
    /// The newest state of what each speaker is saying now.
    unfinished: [Option<Job>; 2],
    /// The text of the last guess, in case it turns out to be the whole phrase.
    known: [Option<(u64, usize, String)>; 2],
    /// Whether the interface shows an unfinished phrase.
    has_draft: [bool; 2],
    /// The phrases of the last moments, to find those that both tracks have heard.
    recent: VecDeque<Segment>,
    /// Since when drafts have been too slow. For a while they are left out then.
    slow_since: Option<Instant>,
    behind: u32,
    send: &'a dyn Fn(Event),
}

impl<'a> Scribe<'a> {
    fn new(recognizer: Box<dyn Recognizer>, language: Option<String>, send: &'a dyn Fn(Event)) -> Self {
        Self {
            recognizer,
            language: Language { fixed: language, ..Language::default() },
            finished: VecDeque::new(),
            unfinished: [None, None],
            known: [None, None],
            has_draft: [false; 2],
            recent: VecDeque::new(),
            slow_since: None,
            behind: 0,
            send,
        }
    }

    fn has_work(&self) -> bool {
        !self.finished.is_empty() || self.unfinished.iter().any(Option::is_some)
    }

    fn sort_in(&mut self, job: Job) {
        let unfinished = &mut self.unfinished[job.speaker as usize];
        match job.kind {
            Kind::Draft | Kind::Guess => *unfinished = Some(job),
            Kind::Echo => {
                *unfinished = None;
                self.draft(job.speaker, String::new());
            }
            Kind::Finished | Kind::Mark => {
                if job.kind == Kind::Finished {
                    *unfinished = None;
                }
                self.finished.push_back(job);
                // When both have been heard at once, the others go first: "me" may be only their echo. A mark keeps
                // its place behind what was said before it: it is as late as the last sound, and the sort leaves
                // what is equally late in the order of its arrival.
                let order = |job: &Job| job.end - if job.speaker == Speaker::Others { 1.0 } else { 0.0 };
                self.finished.make_contiguous().sort_by(|a, b| order(a).total_cmp(&order(b)));
            }
        }
    }

    fn work(&mut self) -> Result<()> {
        if let Some(job) = self.finished.pop_front() {
            if job.kind == Kind::Mark {
                (self.send)(Event::Finished(job.phrase));
                return Ok(());
            }
            return self.write_phrase(job);
        }
        // The one that has waited longest.
        let next = self.unfinished.iter_mut().filter(|job| job.is_some()).min_by(|a, b| {
            let end = |job: &Option<Job>| job.as_ref().map_or(0.0, |job| job.end);
            end(a).total_cmp(&end(b))
        });
        let Some(job) = next.and_then(Option::take) else { return Ok(()) };
        if job.kind == Kind::Draft && self.slow_since.is_some_and(|since| since.elapsed() < TRY_AGAIN) {
            return Ok(());
        }
        let text = self.recognize(&job)?;
        self.draft(job.speaker, text.clone());
        if job.kind == Kind::Guess {
            self.known[job.speaker as usize] = Some((job.phrase, job.spoken, text));
        }
        Ok(())
    }

    fn draft(&mut self, speaker: Speaker, text: String) {
        let has_draft = &mut self.has_draft[speaker as usize];
        if !text.is_empty() || *has_draft {
            *has_draft = !text.is_empty();
            (self.send)(Event::Draft(speaker, text));
        }
    }

    fn write_phrase(&mut self, mut job: Job) -> Result<()> {
        let known = self.known[job.speaker as usize].take();
        let text = match known {
            Some((phrase, spoken, text)) if (phrase, spoken) == (job.phrase, job.spoken) => text,
            _ => {
                self.join_waiting(&mut job);
                self.recognize(&job)?
            }
        };
        if text.is_empty() {
            self.draft(job.speaker, text);
            return Ok(());
        }
        let segment =
            Segment { id: new_id(), start_time: job.start, end_time: job.end, text, speaker: Some(job.speaker) };
        self.recent.retain(|old| old.end_time > segment.start_time - 20.0);
        if job.speaker == Speaker::Me {
            let others: Vec<Segment> =
                self.recent.iter().filter(|s| s.speaker == Some(Speaker::Others)).cloned().collect();
            if is_bleed(&segment, &others) {
                self.draft(job.speaker, String::new());
                return Ok(());
            }
        } else {
            let heard = std::slice::from_ref(&segment);
            let is_echo = |old: &Segment| old.speaker == Some(Speaker::Me) && is_bleed(old, heard);
            for echo in self.recent.iter().filter(|old| is_echo(old)) {
                (self.send)(Event::Gone(echo.id.clone()));
            }
            self.recent.retain(|old| !is_echo(old));
        }
        self.recent.push_back(segment.clone());
        self.has_draft[job.speaker as usize] = false;
        (self.send)(Event::Phrase(segment));
        Ok(())
    }

    /// Adds the next phrases of the same speaker, up to the first one of the other.
    fn join_waiting(&mut self, job: &mut Job) {
        const PAUSE: usize = RATE as usize / 3;
        // Never across a mark: what comes after it belongs to somebody who has asked for the words before it.
        while let Some(next) = self.finished.front()
            && next.kind == Kind::Finished
            && next.speaker == job.speaker
            && job.samples.len() + PAUSE + next.samples.len() < LOOK
        {
            job.samples.extend(std::iter::repeat_n(0.0, PAUSE));
            job.samples.extend_from_slice(&next.samples);
            job.end = next.end;
            self.finished.pop_front();
        }
    }

    fn recognize(&mut self, job: &Job) -> Result<String> {
        let started = Instant::now();
        let quick = job.kind == Kind::Draft;
        let language = self.language.expected(quick);
        let (language, text) = self.recognizer.recognize(&job.samples, language.as_deref(), quick)?;
        if quick {
            self.slow_since = (started.elapsed() > SLOW).then(Instant::now);
        } else {
            self.language.heard(language, job.samples.len());
        }
        Ok(if is_hallucination(&text) { String::new() } else { text })
    }

    fn report_delay(&mut self) {
        let waiting: f64 = self.finished.iter().map(|job| job.end - job.start).sum();
        // A phrase or two are always on their way.
        let behind = if waiting > 12.0 { waiting as u32 } else { 0 };
        if behind != self.behind {
            self.behind = behind;
            (self.send)(Event::Behind(behind));
        }
    }
}

/// Finding out the language takes as long as the text itself, so it is not done for every phrase.
#[derive(Default)]
struct Language {
    /// Chosen by the user.
    fixed: Option<String>,
    last: Option<String>,
    /// How many phrases in a row were in that language.
    times: u32,
    checked: Option<Instant>,
}

impl Language {
    /// Which language to expect. `None` asks the model to find out.
    fn expected(&self, quick: bool) -> Option<String> {
        /// Somebody may switch to English in the middle of a call.
        const LOOK_AGAIN: Duration = Duration::from_secs(60);
        if self.fixed.is_some() {
            return self.fixed.clone();
        }
        let is_sure = self.times >= 2 && self.checked.is_some_and(|checked| checked.elapsed() < LOOK_AGAIN);
        self.last.clone().filter(|_| quick || is_sure)
    }

    fn heard(&mut self, language: String, samples: usize) {
        if self.fixed.is_some() || self.expected(false).is_some() {
            return;
        }
        self.checked = Some(Instant::now());
        if self.last.as_ref() == Some(&language) {
            self.times += 1;
        } else if self.last.is_none() || samples > 2 * RATE as usize {
            // One short word is not enough to change one's mind.
            (self.last, self.times) = (Some(language), 1);
        }
    }
}

/// The scribe alone: jobs are handed to it one by one, and a made-up model answers with what the test wants to hear.
#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// What the model was asked: the language, whether it had to be quick, and how many samples it got.
    type Asked = (Option<String>, bool, usize);

    /// Answers with its lines in turn, and with "тест" in Russian when they are used up.
    #[derive(Clone, Default)]
    struct Script {
        answers: Arc<Mutex<VecDeque<(&'static str, &'static str)>>>,
        asked: Arc<Mutex<Vec<Asked>>>,
    }

    impl Script {
        fn of(answers: &[(&'static str, &'static str)]) -> Self {
            Self { answers: Arc::new(Mutex::new(answers.iter().copied().collect())), ..Self::default() }
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Recognizer for Script {
        fn recognize(&mut self, samples: &[f32], language: Option<&str>, quick: bool) -> Result<(String, String)> {
            self.asked.lock().unwrap().push((language.map(str::to_owned), quick, samples.len()));
            let (language, text) = self.answers.lock().unwrap().pop_front().unwrap_or(("ru", "тест"));
            Ok((language.to_owned(), text.to_owned()))
        }
    }

    fn job(speaker: Speaker, kind: Kind, phrase: u64, start: f64, end: f64) -> Job {
        let spoken = ((end - start) * 31.25) as usize;
        Job {
            speaker,
            kind,
            phrase,
            spoken,
            start,
            end,
            samples: vec![0.1; ((end - start) * f64::from(RATE)) as usize],
        }
    }

    fn phrases(events: &RefCell<Vec<Event>>) -> Vec<Segment> {
        let phrase = |event: &Event| if let Event::Phrase(phrase) = event { Some(phrase.clone()) } else { None };
        events.borrow().iter().filter_map(phrase).collect()
    }

    /// Works until nothing is left to do.
    fn work(scribe: &mut Scribe) {
        while scribe.has_work() {
            scribe.work().unwrap();
        }
    }

    #[test]
    fn the_others_are_written_down_first_and_my_echo_of_them_not_at_all() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script =
            Script::of(&[("ru", "Давайте начнём с главного вопроса"), ("ru", "давайте начнем с главного вопроса")]);
        let mut scribe = Scribe::new(Box::new(script.clone()), None, &send);
        // The microphone has heard the speakers, and its phrase was the first to end.
        scribe.sort_in(job(Speaker::Me, Kind::Finished, 1, 1.1, 3.0));
        scribe.sort_in(job(Speaker::Others, Kind::Finished, 1, 1.0, 3.1));
        work(&mut scribe);
        let written = phrases(&events);
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(
            (written[0].speaker, written[0].text.as_str()),
            (Some(Speaker::Others), "Давайте начнём с главного вопроса")
        );
        assert_eq!(script.asked().len(), 2);
    }

    #[test]
    fn an_echo_that_was_written_down_too_early_is_taken_back() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script = Script::of(&[
            ("ru", "Сколько времени займёт редизайн карточки"),
            ("ru", "А сколько времени займёт редизайн карточки?"),
            ("ru", "Думаю, недели две, если без сюрпризов"),
        ]);
        let mut scribe = Scribe::new(Box::new(script), None, &send);
        // The others are still talking when the microphone has its copy of their first words.
        scribe.sort_in(job(Speaker::Me, Kind::Finished, 1, 10.2, 12.0));
        work(&mut scribe);
        let mine = phrases(&events);
        assert_eq!(mine.len(), 1);
        scribe.sort_in(job(Speaker::Others, Kind::Finished, 1, 10.0, 12.6));
        scribe.sort_in(job(Speaker::Me, Kind::Finished, 2, 13.5, 15.5));
        work(&mut scribe);
        assert!(events.borrow().contains(&Event::Gone(mine[0].id.clone())), "{:?}", events.borrow());
        // What goes on the screen: the question of the others, and my own answer.
        let mut text = crate::live::Text::default();
        events.borrow().iter().cloned().for_each(|event| text.apply(event));
        let said: Vec<_> = text.phrases.iter().map(|phrase| (phrase.speaker.unwrap(), phrase.text.as_str())).collect();
        assert_eq!(
            said,
            [
                (Speaker::Others, "А сколько времени займёт редизайн карточки?"),
                (Speaker::Me, "Думаю, недели две, если без сюрпризов")
            ]
        );
    }

    #[test]
    fn what_whisper_makes_up_for_noise_never_reaches_the_screen() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script = Script::of(&[
            ("ru", "Продолжение следует"),
            ("ru", "Субтитры сделал DimaTorzok"),
            ("en", "Okay. Okay. Okay. Okay. Okay. Okay."),
            ("ru", "..."),
            ("ru", ""),
        ]);
        let mut scribe = Scribe::new(Box::new(script), None, &send);
        // A draft is on the screen when the whole phrase turns out to be nothing.
        scribe.sort_in(job(Speaker::Others, Kind::Draft, 1, 1.0, 2.5));
        work(&mut scribe);
        assert_eq!(*events.borrow(), [Event::Draft(Speaker::Others, "Продолжение следует".into())]);
        scribe.sort_in(job(Speaker::Others, Kind::Finished, 1, 1.0, 4.0));
        work(&mut scribe);
        assert_eq!(
            events.borrow().last(),
            Some(&Event::Draft(Speaker::Others, String::new())),
            "the draft is taken back"
        );
        for phrase in 2..5 {
            scribe.sort_in(job(Speaker::Me, Kind::Finished, phrase, phrase as f64 * 5.0, phrase as f64 * 5.0 + 2.0));
        }
        work(&mut scribe);
        assert_eq!(phrases(&events), [], "{:?}", events.borrow());
        assert_eq!(events.borrow().len(), 2, "and nothing is taken back that was never shown");
    }

    #[test]
    fn a_guess_that_was_right_is_the_phrase_and_one_that_was_wrong_is_read_again() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script = Script::of(&[("ru", "Привет всем"), ("ru", "Начнём"), ("ru", "Начнём с плана на неделю")]);
        let mut scribe = Scribe::new(Box::new(script.clone()), None, &send);
        let guess = Job { spoken: 40, ..job(Speaker::Others, Kind::Guess, 1, 1.0, 2.3) };
        scribe.sort_in(guess);
        work(&mut scribe);
        scribe.sort_in(Job { spoken: 40, ..job(Speaker::Others, Kind::Finished, 1, 1.0, 2.3) });
        work(&mut scribe);
        assert_eq!(script.asked().len(), 1, "the same words are not read twice");
        // The second time the speaker went on after a pause for thought.
        scribe.sort_in(Job { spoken: 30, ..job(Speaker::Others, Kind::Guess, 2, 5.0, 6.0) });
        work(&mut scribe);
        scribe.sort_in(Job { spoken: 90, ..job(Speaker::Others, Kind::Finished, 2, 5.0, 8.0) });
        work(&mut scribe);
        assert_eq!(script.asked().len(), 3);
        let texts: Vec<String> = phrases(&events).into_iter().map(|phrase| phrase.text).collect();
        assert_eq!(texts, ["Привет всем", "Начнём с плана на неделю"]);
        // Each phrase was on the screen as a draft before, and took the place of that draft.
        let mut text = crate::live::Text::default();
        events.borrow().iter().cloned().for_each(|event| text.apply(event));
        assert_eq!(text.drafts, ["", ""]);
    }

    #[test]
    fn only_the_newest_look_at_an_unfinished_phrase_is_worth_reading() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script = Script::default();
        let mut scribe = Scribe::new(Box::new(script.clone()), None, &send);
        // Three drafts of one phrase have piled up while the model was busy.
        for end in [2.5, 4.0, 5.5] {
            scribe.sort_in(job(Speaker::Others, Kind::Draft, 1, 1.0, end));
        }
        work(&mut scribe);
        assert_eq!(script.asked(), [(None, true, (4.5 * f64::from(RATE)) as usize)]);

        // A computer that needs too long for drafts leaves them out, but never a phrase.
        scribe.slow_since = Some(Instant::now());
        scribe.sort_in(job(Speaker::Others, Kind::Draft, 1, 1.0, 7.0));
        work(&mut scribe);
        assert_eq!(script.asked().len(), 1);
        scribe.sort_in(job(Speaker::Others, Kind::Guess, 1, 1.0, 8.0));
        work(&mut scribe);
        scribe.sort_in(job(Speaker::Me, Kind::Finished, 1, 9.0, 10.0));
        work(&mut scribe);
        let quick: Vec<bool> = script.asked().iter().map(|(_, quick, _)| *quick).collect();
        assert_eq!(quick, [true, false, false]);
    }

    #[test]
    fn the_microphone_that_only_heard_the_speakers_leaves_no_draft_behind() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script = Script::of(&[("ru", "Всем привет")]);
        let mut scribe = Scribe::new(Box::new(script.clone()), None, &send);
        scribe.sort_in(job(Speaker::Me, Kind::Draft, 1, 1.0, 2.5));
        work(&mut scribe);
        // A newer draft is waiting when the ears find out that it was the others all along.
        scribe.sort_in(job(Speaker::Me, Kind::Draft, 1, 1.0, 4.0));
        scribe.sort_in(Job { samples: Vec::new(), ..job(Speaker::Me, Kind::Echo, 1, 1.0, 4.5) });
        work(&mut scribe);
        assert_eq!(
            *events.borrow(),
            [Event::Draft(Speaker::Me, "Всем привет".into()), Event::Draft(Speaker::Me, String::new())]
        );
        assert_eq!(script.asked().len(), 1, "nothing is read for an echo");
    }

    #[test]
    fn phrases_that_have_waited_are_read_together_but_each_side_for_itself() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script = Script::of(&[("ru", "раз"), ("ru", "два"), ("ru", "три"), ("ru", "четыре")]);
        let mut scribe = Scribe::new(Box::new(script.clone()), None, &send);
        let second = RATE as usize;
        // Ten phrases of the others, three seconds each. Between the eighth and the ninth I said something.
        for phrase in 0..10u64 {
            let start = phrase as f64 * 4.0;
            scribe.sort_in(job(Speaker::Others, Kind::Finished, phrase, start, start + 3.0));
        }
        scribe.sort_in(job(Speaker::Me, Kind::Finished, 1, 31.5, 33.0));
        scribe.report_delay();
        assert_eq!(events.borrow().last(), Some(&Event::Behind(31)), "half a minute of talk is waiting");
        work(&mut scribe);
        scribe.report_delay();
        assert_eq!(events.borrow().last(), Some(&Event::Behind(0)));

        let asked: Vec<usize> = script.asked().iter().map(|(_, _, samples)| *samples).collect();
        // Eight phrases with a third of a second between them, which is as much as the model can look at. Then
        // mine, then the last two of the others.
        let together = |count: usize| count * 3 * second + (count - 1) * (second / 3);
        assert_eq!(asked, [together(8), second * 3 / 2, together(2)], "in samples");
        let written: Vec<_> = phrases(&events).iter().map(|p| (p.speaker.unwrap(), p.start_time, p.end_time)).collect();
        assert_eq!(written, [(Speaker::Others, 0.0, 31.0), (Speaker::Me, 31.5, 33.0), (Speaker::Others, 32.0, 39.0)]);
    }

    #[test]
    fn the_language_is_found_out_once_and_looked_at_again_after_a_minute() {
        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let answers = [("ru", "раз"), ("ru", "дв"), ("ru", "два"), ("ru", "три"), ("en", "four"), ("ru", "пять")];
        let script = Script::of(&answers);
        let mut scribe = Scribe::new(Box::new(script.clone()), None, &send);
        let say = |scribe: &mut Scribe, kind: Kind, phrase: u64| {
            scribe.sort_in(job(Speaker::Others, kind, phrase, phrase as f64 * 10.0, phrase as f64 * 10.0 + 3.0));
            work(scribe);
        };
        say(&mut scribe, Kind::Finished, 1);
        // A draft has no time to find out the language. It takes the one of the phrase before.
        say(&mut scribe, Kind::Draft, 2);
        say(&mut scribe, Kind::Finished, 2);
        say(&mut scribe, Kind::Finished, 3);
        let languages = || script.asked().into_iter().map(|(language, ..)| language).collect::<Vec<_>>();
        let russian = Some("ru".to_owned());
        assert_eq!(languages(), [None, russian.clone(), None, russian.clone()], "twice in a row is enough");

        // A minute later somebody may have switched to English. If this computer has been running for a minute.
        if let Some(long_ago) = Instant::now().checked_sub(Duration::from_secs(61)) {
            scribe.language.checked = Some(long_ago);
            say(&mut scribe, Kind::Finished, 4);
            say(&mut scribe, Kind::Finished, 5);
            assert_eq!(languages()[4..], [None, None], "English was heard, so the next phrase is looked at as well");
        }
    }

    #[test]
    fn one_short_word_does_not_change_the_language_and_the_users_choice_is_never_doubted() {
        let mut language = Language::default();
        language.heard("ru".into(), 3 * RATE as usize);
        // "Okay", said by somebody who speaks Russian.
        language.heard("en".into(), RATE as usize / 2);
        assert_eq!(language.expected(true).as_deref(), Some("ru"));
        assert_eq!(language.expected(false), None, "one phrase is not enough to be sure");
        language.heard("ru".into(), 3 * RATE as usize);
        assert_eq!(language.expected(false).as_deref(), Some("ru"));
        // A long English phrase is different, once the language is looked at again.
        language.times = 1;
        language.heard("en".into(), 5 * RATE as usize);
        assert_eq!(language.expected(true).as_deref(), Some("en"));

        let events = RefCell::new(Vec::new());
        let send = |event| events.borrow_mut().push(event);
        let script = Script::of(&[("en", "one"), ("en", "two"), ("en", "three")]);
        let mut scribe = Scribe::new(Box::new(script.clone()), Some("de".into()), &send);
        for (phrase, kind) in [Kind::Finished, Kind::Draft, Kind::Guess].into_iter().enumerate() {
            scribe.sort_in(job(Speaker::Me, kind, phrase as u64, phrase as f64 * 10.0, phrase as f64 * 10.0 + 3.0));
            work(&mut scribe);
        }
        assert!(script.asked().iter().all(|(language, ..)| language.as_deref() == Some("de")), "{:?}", script.asked());
    }
}
