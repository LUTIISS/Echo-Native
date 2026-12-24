//! The connection to a language model as the interface sees it: what is chosen, and whether it works.

use std::path::Path;
use std::sync::mpsc::{self, Receiver};

use echo_ai::chat::{self, Connection, Model, Problem};
use echo_ai::{Kind, Service, secret};
use echo_core::settings::{Settings, data_dir};

use crate::i18n::{Strings, fill};

/// Questions need a quick model, and a summary a thorough one. By default it is the same.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Hints,
    Summary,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Unknown,
    Checking,
    Ready(Vec<Model>),
    Broken(Problem),
}

pub struct Ai {
    pub state: State,
    checking: Option<Receiver<Result<Vec<Model>, Problem>>>,
    /// Typed, but not saved yet.
    pub key: String,
    /// Asks a service for its models, on a thread of its own. Tests put a slow service in its place.
    pub lister: fn(&Connection) -> anyhow::Result<Vec<Model>>,
}

impl Default for Ai {
    fn default() -> Self {
        Self { state: State::default(), checking: None, key: String::new(), lister: chat::models }
    }
}

impl Ai {
    /// Checks a connection once more. What is known about it stays on the screen until there is news.
    pub fn look_again(&mut self, ctx: &egui::Context, settings: &Settings) {
        if self.state == State::Checking {
            return;
        }
        let known = std::mem::take(&mut self.state);
        self.check(ctx, settings, None);
        if self.checking.is_some() && matches!(known, State::Ready(_)) {
            self.state = known;
        }
    }

    /// Finds out in the background whether the chosen service can be used. A new key is saved first.
    pub fn check(&mut self, ctx: &egui::Context, settings: &Settings, key: Option<String>) {
        let Some(connection) = connection(settings, Purpose::Hints) else {
            *self = Self { lister: self.lister, ..Self::default() };
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let (ctx, lister) = (ctx.clone(), self.lister);
        std::thread::spawn(move || {
            let saved = key.map_or(Ok(()), |key| secret::save(connection.service, key.trim()));
            let result = saved.and_then(|()| lister(&connection));
            let _ = sender.send(result.map_err(|error| {
                log::warn!("{:?} cannot be used: {error:#}", connection.service);
                Problem::of(&error)
            }));
            ctx.request_repaint();
        });
        (self.state, self.checking) = (State::Checking, Some(receiver));
    }

    /// Also `true` while something that is known already is being checked once more.
    pub fn is_checking(&self) -> bool {
        self.checking.is_some()
    }

    pub fn update(&mut self) {
        if let Some(result) = self.checking.as_ref().and_then(|checking| checking.try_recv().ok()) {
            self.checking = None;
            self.state = match result {
                Ok(models) => State::Ready(models),
                Err(problem) => State::Broken(problem),
            };
        }
    }
}

/// The name under which a service is kept in the settings.
pub fn id(service: Service) -> String {
    serde_json::to_value(service).ok().and_then(|id| id.as_str().map(str::to_owned)).unwrap_or_default()
}

pub fn service(settings: &Settings) -> Option<Service> {
    let id = settings.ai.service.as_deref()?;
    Service::ALL.into_iter().find(|service| self::id(*service) == id)
}

pub fn connection(settings: &Settings, purpose: Purpose) -> Option<Connection> {
    let service = service(settings)?;
    let models = settings.ai.models.get(&id(service)).cloned().unwrap_or_default();
    let model = match purpose {
        Purpose::Hints => models.hints,
        Purpose::Summary => models.summary.or(models.hints),
    };
    let address = settings.ai.address.clone().filter(|_| service.kind() == Kind::Custom);
    Some(Connection { address, ..Connection::new(service, model) })
}

/// A list of models up to this length is read through. A longer one is searched.
pub const SHORT_LIST: usize = 8;

/// Models for a list to choose from: what the service calls each of them, and its name for people.
pub fn named(models: &[Model]) -> Vec<(String, String)> {
    models.iter().map(|model| (model.id.clone(), model.name.clone())).collect()
}

/// The model that a purpose is served by: the choice of the user, or the one that the service begins with.
pub fn model(settings: &Settings, purpose: Purpose) -> Option<String> {
    let connection = connection(settings, purpose)?;
    connection.model.or(connection.service.default_model().map(str::to_owned))
}

/// Makes a model the one for a purpose, with the service that is chosen now. Saving the settings is up to whoever
/// asks: a running call follows them from there.
pub fn choose(settings: &mut Settings, purpose: Purpose, model: String) {
    let Some(service) = service(settings) else { return };
    let models = settings.ai.models.entry(id(service)).or_default();
    match purpose {
        Purpose::Hints => models.hints = Some(model),
        Purpose::Summary => models.summary = Some(model),
    }
}

/// Who has written something, for people: "Claude Opus".
pub fn author(settings: &Settings, purpose: Purpose, state: &State) -> String {
    let Some(service) = service(settings) else { return String::new() };
    let service = service.name();
    let model = model(settings, purpose).unwrap_or_default();
    let name = match state {
        State::Ready(models) => models.iter().find(|known| known.id == model).map(|known| known.name.clone()),
        _ => None,
    };
    let name = name.unwrap_or(model);
    if name.to_lowercase().starts_with(&service.to_lowercase()) { name } else { format!("{service} {name}") }
}

/// How a service is called in a list, and what is needed for it.
pub fn label(service: Service, t: &Strings) -> (String, String) {
    let note = match service.kind() {
        Kind::Subscription => t.ai_subscription.clone(),
        Kind::Key => t.ai_by_key.clone(),
        Kind::Local => t.ai_local.clone(),
        Kind::Custom => String::new(),
    };
    let name = if service == Service::Custom { t.ai_own_server.clone() } else { service.name().to_owned() };
    (name, note)
}

/// Says what is wrong in the language of the user.
pub fn explain(problem: &Problem, service: Option<Service>, t: &Strings) -> String {
    let name = service.map_or("", Service::name);
    let program = service.and_then(Service::program).map_or(name, |(name, _)| name);
    match problem {
        Problem::NotInstalled => fill(&t.ai_not_installed, &[("program", program)]),
        Problem::SignedOut => fill(&t.ai_signed_out, &[("program", program)]),
        Problem::NoKey => t.ai_no_key.clone(),
        Problem::WrongKey(error) => fill(&t.ai_wrong_key, &[("error", error)]),
        Problem::NoAddress => t.ai_no_address.clone(),
        Problem::NoModel => t.ai_no_model.clone(),
        Problem::Unreachable(_) if service.is_some_and(|service| service.kind() == Kind::Local) => {
            fill(&t.ai_start_program, &[("name", name)])
        }
        Problem::Unreachable(error) => fill(&t.ai_unreachable, &[("name", name), ("error", error)]),
        Problem::Ended => fill(&t.ai_ended, &[("program", program)]),
        Problem::Empty => t.ai_empty.clone(),
        Problem::Said(text) => text.clone(),
    }
}

/// Opens a terminal in which the official program signs in. It asks its questions there, and Echo never sees an
/// account or a password.
pub fn sign_in(service: Service) -> anyhow::Result<()> {
    let Some((program, arguments)) = service.sign_in() else { return Ok(()) };
    let dir = data_dir().join("ai");
    std::fs::create_dir_all(&dir)?;
    open_terminal(&dir, &program, arguments)
}

#[cfg(target_os = "macos")]
fn open_terminal(dir: &Path, program: &Path, arguments: &str) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join("sign-in.command");
    let program = program.to_string_lossy().replace('\'', r"'\''");
    // A login shell, because a program that came with npm looks for node.
    std::fs::write(&file, format!("#!/bin/zsh -il\ncd \"${{0:h}}\"\nclear\n'{program}' {arguments}\n"))?;
    std::fs::set_permissions(&file, PermissionsExt::from_mode(0o700))?;
    std::process::Command::new("open").arg(file).spawn()?;
    Ok(())
}

#[cfg(windows)]
fn open_terminal(dir: &Path, program: &Path, arguments: &str) -> anyhow::Result<()> {
    let file = dir.join("sign-in.cmd");
    std::fs::write(&file, script(program, arguments))?;
    open_apart(file)
}

/// In UTF-8, because the path may have any letters. The window stays open, to show how it went.
#[cfg(windows)]
fn script(program: &Path, arguments: &str) -> String {
    let program = program.to_string_lossy().replace('%', "%%");
    format!("@echo off\r\nchcp 65001 > nul\r\ncall \"{program}\" {arguments}\r\ncmd /k\r\n")
}

/// Has the desktop open a file or an address. Whatever Echo starts itself belongs to its family, and a recording of
/// the whole computer leaves that out: a browser that was opened from here would be silent in every call.
#[cfg(windows)]
pub fn open_apart(target: impl AsRef<std::ffi::OsStr>) -> anyhow::Result<()> {
    std::process::Command::new("explorer").arg(target).spawn()?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn open_terminal(dir: &Path, program: &Path, arguments: &str) -> anyhow::Result<()> {
    let mut run = std::process::Command::new("x-terminal-emulator");
    run.arg("-e").arg(program).args(arguments.split_whitespace()).current_dir(dir).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use echo_core::settings::Models;

    use super::*;

    #[test]
    #[cfg(windows)]
    fn a_program_in_any_folder_can_be_started_in_a_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Имя & Co");
        std::fs::create_dir(&folder).unwrap();
        let program = folder.join("claude.cmd");
        std::fs::write(&program, "@echo %1 and %2\r\n").unwrap();
        let file = dir.path().join("sign-in.cmd");
        std::fs::write(&file, script(&program, "auth login")).unwrap();
        let mut run = std::process::Command::new("cmd");
        // Without anybody at the keyboard the window closes by itself.
        let output = run.arg("/c").arg(&file).stdin(std::process::Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(said.contains("auth and login"), "{said} {}", String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    fn every_service_is_found_again_by_its_name_in_the_settings() {
        for service in Service::ALL {
            let mut settings = Settings::default();
            settings.ai.service = Some(id(service));
            assert_eq!(super::service(&settings), Some(service));
        }
        let mut settings = Settings::default();
        assert_eq!(connection(&settings, Purpose::Hints), None, "nothing is sent anywhere by default");
        settings.ai.service = Some("open-router".into());
        settings.ai.models.insert("open-router".into(), Models { hints: Some("fast".into()), summary: None });
        let model = |settings: &Settings, purpose| connection(settings, purpose).unwrap().model;
        assert_eq!(model(&settings, Purpose::Summary).as_deref(), Some("fast"));
        settings.ai.service = Some("claude".into());
        assert_eq!(model(&settings, Purpose::Hints), None, "another service has its own models");
    }
}
