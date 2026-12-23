//! The log file. A file of its own, because a program has one log and this test sets it up.

/// One test for everything: the log can be started only once.
#[test]
fn the_log_is_kept_in_a_file_and_never_stops_echo() {
    let dir = tempfile::tempdir().unwrap();

    // A folder that cannot be made. Echo works without a log then.
    let file = dir.path().join("файл");
    std::fs::write(&file, "").unwrap();
    echo::logger::start(&file.join("logs"));
    assert_eq!(echo::logger::file(), None);
    log::error!(target: "echo", "nobody hears this, and nothing breaks");

    // The log of earlier days has grown too long. It is put aside, once.
    let logs = dir.path().join("Журнал");
    std::fs::create_dir_all(&logs).unwrap();
    let old = "старое\n".repeat(200_000);
    std::fs::write(logs.join("echo.log"), &old).unwrap();
    echo::logger::start(&logs);
    assert_eq!(echo::logger::file(), Some(logs.join("echo.log").as_path()));
    assert_eq!(std::fs::read_to_string(logs.join("echo.old.log")).unwrap(), old);

    log::info!(target: "echo::app", "Echo начинает работу");
    log::info!(target: "some_library", "chatter");
    log::warn!(target: "some_library", "a warning of a library");
    log::debug!(target: "echo::app", "details");
    let text = std::fs::read_to_string(logs.join("echo.log")).unwrap();
    assert!(text.contains("INFO  echo::app: Echo начинает работу\n"), "{text}");
    assert!(
        text.contains("a warning of a library") && !text.contains("chatter") && !text.contains("details"),
        "{text}"
    );
    assert!(text.lines().all(|line| line.starts_with("20")), "every line begins with its time: {text}");

    // A second start changes nothing: the first log goes on.
    echo::logger::start(&dir.path().join("другая папка"));
    log::warn!(target: "echo", "still here");
    assert!(std::fs::read_to_string(logs.join("echo.log")).unwrap().contains("still here"));
}
