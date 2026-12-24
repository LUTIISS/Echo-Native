//! Echo itself, started as its own helper: `echo --bubble`, the sign above the Dock that a dictation is being heard.
//! The real one is a window. This one writes down what it is told to show, and no window appears anywhere.
//!
//! Every line that arrives on the standard input is a picture. Files next to the program:
//!
//! - `echo-bubble-shown`, for the test: `started` for every start, then every picture as it came, and `closed` when
//!   the input has closed and the bubble has ended with it.
//! - `echo-bubble-dies-after`, from the test: how many pictures a bubble shows before it ends by itself, like one
//!   that has crashed. It is read once, at the start.

use crate::{lines, note, read};

pub fn run(arguments: &[String]) -> i32 {
    if arguments.first().map(String::as_str) != Some("--bubble") {
        eprintln!("the stand-in for Echo is only its bubble: echo --bubble");
        return 64;
    }
    let most = read("echo-bubble-dies-after").and_then(|count| count.trim().parse::<usize>().ok());
    note("echo-bubble-shown", "started");
    for (count, picture) in lines().enumerate() {
        note("echo-bubble-shown", &picture);
        if most.is_some_and(|most| count + 1 >= most) {
            eprintln!("the bubble has crashed");
            return 1;
        }
    }
    note("echo-bubble-shown", "closed");
    0
}
