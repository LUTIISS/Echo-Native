//! A computer on which Echo has never been used: the speech model is not there yet, and it is 1.6 GB away.

mod common;

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use common::Screen;
use echo::app::View;
use echo_core::download::Model;
use echo_core::tools::Tools;

const MODEL: &[u8] = b"a very small model";
/// The model of the tests is a few letters long.
const SMALL: &str = "Скачать модель распознавания (0.0 ГБ)";
const OFFER: &str = "Скачать модель распознавания (1.6 ГБ)";

/// What somebody finds at the address of the model.
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    TheModel,
    NotFound,
    /// The call is taken, and then nothing comes: a network that has fallen asleep.
    Silence,
}

/// A place on this computer in the role of the server with the model, so that no test needs a network.
fn server(answer: Answer) -> (String, Arc<Mutex<Answer>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/model.bin", listener.local_addr().unwrap());
    let answer = Arc::new(Mutex::new(answer));
    let current = answer.clone();
    std::thread::spawn(move || {
        let mut waiting = Vec::new();
        for mut call in listener.incoming().flatten() {
            let mut request = [0u8; 2048];
            let _ = call.read(&mut request);
            let answer = *current.lock().unwrap();
            let _ = match answer {
                Answer::TheModel => {
                    let head =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", MODEL.len());
                    call.write_all(head.as_bytes()).and_then(|()| call.write_all(MODEL))
                }
                Answer::NotFound => {
                    call.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                }
                Answer::Silence => {
                    waiting.push(call);
                    Ok(())
                }
            };
        }
    });
    (address, answer)
}

/// Echo with everything but the model, which it will look for at `address` and keep in `dir`.
fn new_computer(dir: &Path, model: &'static Model) -> Screen {
    let mut screen = Screen::with_tools(true, Tools { model: None, ..common::installed() });
    screen.app().model_source = (model, dir.join("Модели"));
    screen.settle();
    screen
}

fn small(address: String) -> &'static Model {
    Model::for_test("ggml-test.bin", MODEL, address)
}

/// As large as the real one, for downloads that never get to their end: the screen then looks as it really does.
fn large(address: String) -> &'static Model {
    Model::made_up("ggml-test.bin", 1_624_555_275, "0".repeat(64), address)
}

#[test]
fn the_model_is_downloaded_from_the_start_screen() {
    let dir = tempfile::tempdir().unwrap();
    let (address, _) = server(Answer::TheModel);
    let mut screen = new_computer(dir.path(), small(address));
    assert!(screen.has(SMALL), "the first thing a new user sees");
    assert!(!screen.app().tools.is_ready());

    screen.click(SMALL);
    screen.wait("the download", |app| app.download.is_none());
    let model = dir.path().join("Модели").join("ggml-test.bin");
    assert_eq!(std::fs::read(&model).unwrap(), MODEL);
    assert_eq!(screen.app().tools.model.as_deref(), Some(model.as_path()));
    assert!(screen.app().tools.is_ready());
    assert!(!screen.has(SMALL), "nothing is offered twice");
    assert!(screen.app().download_problem.is_none());
    assert!(!dir.path().join("Модели").join("ggml-test.bin.part").exists());

    // From now on a file is taken.
    let film = dir.path().join("Лекция.mp4");
    std::fs::write(&film, "a film").unwrap();
    screen.drop_files(&[film]);
    assert!(matches!(screen.app().view, View::Session(_)));
}

/// A download takes minutes and nobody watches it all the time. Why it has ended has to be there when they look.
#[test]
fn a_download_that_fails_says_why_until_the_next_try() {
    let dir = tempfile::tempdir().unwrap();
    let (address, answer) = server(Answer::NotFound);
    let mut screen = new_computer(dir.path(), large(address.clone()));
    screen.click(OFFER);
    screen.wait("the end of the try", |app| app.download.is_none());
    assert!(screen.shows("Сервер с моделью ответил ошибкой. Попробуйте позже."), "in the language of the user");
    assert!(screen.shows("curl: (22) The requested URL returned error: 404"), "and the reason for whoever is asked");
    assert!(!screen.shows("exit status"), "but not everything a program has to say");
    assert!(screen.app().tools.model.is_none());
    // Half a minute later it is still there.
    screen.harness.run_steps(120);
    assert!(screen.shows("Сервер с моделью ответил ошибкой") && screen.has(OFFER));
    screen.save("download-failed-dark");

    // The server is well again.
    *answer.lock().unwrap() = Answer::TheModel;
    screen.app().model_source.0 = small(address);
    screen.settle();
    screen.click(SMALL);
    assert!(!screen.shows("Сервер с моделью ответил ошибкой"), "a new try begins with a clean screen");
    screen.wait("the download", |app| app.download.is_none());
    assert!(screen.app().tools.is_ready() && screen.app().download_problem.is_none());
}

/// A computer without the internet: the name of the server cannot even be looked up.
#[test]
fn without_a_connection_the_user_is_told_to_check_it() {
    let dir = tempfile::tempdir().unwrap();
    // Nobody listens there: the port is given back before anybody could.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/model.bin", listener.local_addr().unwrap());
    drop(listener);
    let mut screen = new_computer(dir.path(), large(address));
    screen.click(OFFER);
    screen.wait("the end of the try", |app| app.download.is_none());
    assert!(screen.shows("Нет связи с сервером, где лежит модель"), "{:?}", screen.app().download_problem);
    assert!(screen.has(OFFER));
}

#[test]
fn a_download_can_be_stopped_and_files_wait_until_it_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let (address, _) = server(Answer::Silence);
    let mut screen = new_computer(dir.path(), large(address));
    screen.click(OFFER);
    assert!(screen.app().download.is_some());
    assert!(!screen.has(OFFER) && screen.has("Отмена"), "the progress has taken the place of the offer");
    screen.save("downloading-dark");

    let film = dir.path().join("Лекция.mp4");
    std::fs::write(&film, "a film").unwrap();
    screen.drop_files(&[film]);
    assert!(screen.shows("Модель распознавания ещё скачивается"));
    assert!(screen.app().sessions.is_empty() && screen.app().view == View::Drop);

    let begun = std::time::Instant::now();
    screen.click("Отмена");
    assert!(screen.app().download.is_none() && screen.has(OFFER));
    assert!(begun.elapsed() < std::time::Duration::from_secs(5), "stopping must not hold up the window");
    assert!(screen.app().download_problem.is_none(), "a stop that was asked for is no failure");
}
