//! Lists what can be recorded. Needs no permission and records nothing.
//!
//! `cargo run -p echo-capture --example sources`

fn main() -> anyhow::Result<()> {
    println!("Microphones: {:?}", echo_capture::microphones());
    for app in echo_capture::apps()? {
        println!("{} {}  ({})", if app.is_playing { "playing" } else { "quiet  " }, app.name, app.id);
    }
    Ok(())
}
