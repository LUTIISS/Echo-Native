//! Runs the real pipeline without a window.
//!
//! `cargo run -p echo-core --example transcribe -- <library> <file or recorded call folder>`

use std::path::PathBuf;

use echo_core::queue::{Event, Job, Queue, Source};
use echo_core::tools::Tools;
use echo_core::transcribe::{Cancel, Options};
use echo_core::{Library, Recording, text};

fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(library), Some(path)) = (arguments.next(), arguments.next()) else {
        anyhow::bail!("usage: transcribe <library> <file or call folder>");
    };
    let library = Library::open(library)?;
    let tools = Tools::find();
    println!("{tools:#?}");
    let source = if path.is_dir() {
        let call = Recording::unfinished(&library).into_iter().find(|r| r.dir == path);
        Source::Call(call.ok_or_else(|| anyhow::anyhow!("no recording.json in {}", path.display()))?)
    } else {
        Source::File(path)
    };
    let queue = Queue::new(|| {});
    queue.add(Job {
        id: "example".into(),
        source,
        options: Options { language: None, use_gpu: true },
        tools,
        library,
        cancel: Cancel::default(),
    });
    let names = text::SpeakerNames { me: "Я", others: "Собеседники" };
    for (_, event) in &queue.events {
        match event {
            Event::Segments(segments) => println!("  live: {}", text::timestamped(&segments, None)),
            Event::Done(entry) => {
                println!("{}", text::timestamped(&entry.segments, Some(names)));
                println!("{:?}, {:.1}x", entry.detected_language, entry.speed_ratio());
                return Ok(());
            }
            Event::Failed(message) => anyhow::bail!(message),
            other => println!("{other:?}"),
        }
    }
    Ok(())
}
