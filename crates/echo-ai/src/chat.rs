//! One conversation with a model, whichever way it is connected.

use anyhow::Result;
use echo_core::transcribe::Cancel;

use crate::service::{Kind, Service};
use crate::{claude, codex, gemini, http, secret};

/// Everything that is needed to reach a model.
#[derive(Clone, PartialEq)]
pub struct Connection {
    pub service: Service,
    /// By the name the service uses. `None` leaves the choice to the service.
    pub model: Option<String>,
    /// For servers without a known address.
    pub address: Option<String>,
    /// `None` takes the key from the system's password store when the conversation begins.
    pub key: Option<String>,
}

/// Written by hand, because whatever is printed like this may end up in a log, and a key must not.
impl std::fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Connection")
            .field("service", &self.service)
            .field("model", &self.model)
            .field("address", &self.address)
            .field("key", &self.key.as_ref().map(|_| "***"))
            .finish()
    }
}

impl Connection {
    pub fn new(service: Service, model: Option<String>) -> Self {
        Self { service, model, address: None, key: None }
    }

    pub(crate) fn model(&self) -> Option<&str> {
        self.model.as_deref().or(self.service.default_model())
    }

    pub(crate) fn address(&self) -> Result<String> {
        let address = self.address.as_deref().or(self.service.address()).unwrap_or_default().trim();
        if address.is_empty() {
            return Err(Problem::NoAddress.into());
        }
        Ok(address.trim_end_matches('/').to_owned())
    }

    /// Only services with a key ever get to see one.
    pub(crate) fn key(&self) -> Result<Option<String>> {
        let key = match (self.service.kind(), &self.key) {
            (Kind::Subscription | Kind::Local, _) => return Ok(None),
            (_, Some(key)) => Some(key.clone()),
            (_, None) => secret::load(self.service)?,
        };
        if key.is_none() && self.service.kind() == Kind::Key {
            return Err(Problem::NoKey.into());
        }
        Ok(key)
    }

    /// About how many bytes of text the model can hold in mind. Models on this computer have a short memory, and forget
    /// the beginning of anything longer without a word.
    pub fn room(&self) -> usize {
        match self.service {
            Service::Claude | Service::Anthropic => 1_500_000,
            Service::Ollama => 45_000,
            Service::LmStudio => 24_000,
            _ => 400_000,
        }
    }
}

/// How long the model may think before it speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effort {
    /// For a hint in the middle of a conversation.
    Low,
    /// For a summary, where nobody is waiting for the first word.
    Medium,
}

impl Effort {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
        }
    }
}

/// What the user can do something about.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("the program is not installed")]
    NotInstalled,
    #[error("signed out")]
    SignedOut,
    #[error("no key")]
    NoKey,
    /// In the service's own words.
    #[error("the key was turned down: {0}")]
    WrongKey(String),
    #[error("no address")]
    NoAddress,
    #[error("no model chosen")]
    NoModel,
    /// Nothing answers at this address.
    #[error("no connection: {0}")]
    Unreachable(String),
    #[error("the program ended")]
    Ended,
    /// It is done and has said nothing.
    #[error("no answer")]
    Empty,
    /// In the service's own words.
    #[error("{0}")]
    Said(String),
}

impl Problem {
    pub fn of(error: &anyhow::Error) -> Self {
        error.downcast_ref().cloned().unwrap_or_else(|| Self::Said(format!("{error:#}")))
    }
}

/// A conversation that remembers what has been said.
pub trait Chat: Send {
    /// Sends a message and passes on the answer piece by piece. After a [`echo_core::transcribe::Cancelled`] the
    /// conversation can go on.
    fn ask(&mut self, message: &str, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<()>;
}

/// Opens a conversation. For a subscription this starts its program, so it pays to do it before the first question.
pub fn open(connection: &Connection, instructions: &str, effort: Effort) -> Result<Box<dyn Chat>> {
    Ok(match connection.service {
        Service::Claude => Box::new(claude::Claude::open(connection, instructions, effort)?),
        Service::ChatGpt => Box::new(codex::Codex::open(connection, instructions, effort)?),
        Service::Gemini => Box::new(gemini::Gemini::open(connection, instructions, effort)?),
        _ => Box::new(http::Http::open(connection, instructions, effort)?),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub name: String,
}

/// The models of a service. Also the quickest way to find out whether it can be used at all.
pub fn models(connection: &Connection) -> Result<Vec<Model>> {
    match connection.service {
        Service::Claude => claude::models(),
        Service::ChatGpt => codex::models(connection),
        Service::Gemini => gemini::models(),
        _ => http::models(connection),
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context as _;

    use super::*;

    #[test]
    fn an_address_from_the_settings_is_tidied_up() {
        let typed = |address: &str| {
            let connection = Connection { address: Some(address.into()), ..Connection::new(Service::Custom, None) };
            connection.address().map_err(|error| Problem::of(&error))
        };
        assert_eq!(typed(" http://localhost:8080/v1/ \n").unwrap(), "http://localhost:8080/v1");
        assert_eq!(typed("https://example.com/api//").unwrap(), "https://example.com/api");
        assert_eq!([typed(""), typed("  "), typed("\n")], [(); 3].map(|()| Err(Problem::NoAddress)));
        let nothing_typed = Connection::new(Service::Custom, None).address();
        assert_eq!(Problem::of(&nothing_typed.unwrap_err()), Problem::NoAddress);
        assert_eq!(Connection::new(Service::Ollama, None).address().unwrap(), "http://127.0.0.1:11434/v1");
    }

    /// Looking for a key may make the system ask the user. A service that needs none never gets that far, and never
    /// sees one that happens to be there.
    #[test]
    fn only_services_with_a_key_are_given_one() {
        for service in Service::ALL {
            let needs_none = matches!(service.kind(), Kind::Subscription | Kind::Local);
            let with_key = Connection { key: Some("secret".into()), ..Connection::new(service, None) };
            assert_eq!(with_key.key().unwrap(), (!needs_none).then(|| "secret".to_owned()), "{service:?}");
            if needs_none {
                assert_eq!(Connection::new(service, None).key().unwrap(), None, "{service:?}");
            }
        }
    }

    #[test]
    fn the_choice_of_the_user_comes_before_the_model_to_begin_with() {
        assert_eq!(Connection::new(Service::Claude, None).model(), Some("opus"));
        assert_eq!(Connection::new(Service::Claude, Some("sonnet".into())).model(), Some("sonnet"));
        assert_eq!(Connection::new(Service::OpenAi, None).model(), None);
        let room = |service| Connection::new(service, None).room();
        assert!(room(Service::LmStudio) < room(Service::Ollama) && room(Service::Ollama) < room(Service::OpenAi));
        assert!(room(Service::OpenAi) < room(Service::Claude) && room(Service::Claude) == room(Service::Anthropic));
    }

    #[test]
    fn a_problem_is_found_under_whatever_was_added_to_it() {
        let signed_out = Err::<(), _>(Problem::SignedOut).context("Codex").context("while the call began");
        assert_eq!(Problem::of(&signed_out.unwrap_err()), Problem::SignedOut);
        let other = anyhow::anyhow!("the pipe is closed").context("Codex does not listen");
        assert_eq!(Problem::of(&other), Problem::Said("Codex does not listen: the pipe is closed".into()));
    }
}
