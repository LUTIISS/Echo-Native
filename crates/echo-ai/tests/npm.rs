//! Claude Code the way npm installs it on Windows: a `.cmd` file that starts the real program. Windows runs such a
//! file through `cmd.exe`, which has rules of its own for quotation marks, and ending it ends only `cmd.exe`.
//!
//! Written on a Mac, where it cannot run: the first run on Windows will show whether it is right.
#![cfg(windows)]

mod support;

use std::time::Duration;

use echo_ai::Service;
use echo_ai::chat::{self, Connection, Effort};
use echo_ai::program::STAND_INS;
use support::{Hold, ask};

#[test]
fn a_program_behind_a_cmd_file_is_used_like_any_other() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("npm").join("Программы и файлы");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("real")).unwrap();
    echo_stand_in::place(&dir.join("real"), "claude");
    std::fs::write(dir.join("claude.cmd"), "@\"%~dp0real\\claude.exe\" %*\r\n").unwrap();
    STAND_INS.set(dir.clone()).unwrap();
    echo_core::settings::DATA_DIR.get_or_init(|| dir.join("Данные Echo"));

    let connection = Connection::new(Service::Claude, None);
    assert_eq!(chat::models(&connection).unwrap()[0].id, "opus");
    assert_eq!(Service::Claude.sign_in(), Some((dir.join("claude.cmd"), "auth login")));

    let instructions = "Отвечай коротко.\nNever say \"maybe\".";
    let mut claude = chat::open(&connection, instructions, Effort::Low).unwrap();
    // The two empty arguments, which switch off the tools and the settings, are the ones that get lost most easily.
    let arguments = ask(&mut *claude, "stand-in, which arguments").unwrap();
    let arguments: Vec<&str> = arguments.split('\n').collect();
    assert_eq!(arguments[8..13], ["--tools", "", "--strict-mcp-config", "--setting-sources", ""], "{arguments:?}");
    assert_eq!(arguments.len(), 20, "{arguments:?}");
    assert_eq!(ask(&mut *claude, "stand-in, which instructions").unwrap(), instructions);
    let said = "stand-in, say it back\nПривет, «мир»! \"quotes\" %PATH% ^ & | 日本語";
    assert_eq!(ask(&mut *claude, said).unwrap(), said);

    let hold = Hold::new();
    assert_eq!(ask(&mut *claude, &hold.wish()).unwrap(), "holding");
    drop(claude);
    assert!(hold.is_let_go(Duration::from_secs(20)), "the real program is still running behind its .cmd file");
}
