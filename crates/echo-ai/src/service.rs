//! Which language models can be connected, and where they are.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::program;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Service {
    Claude,
    ChatGpt,
    Gemini,
    Anthropic,
    OpenAi,
    GoogleAi,
    DeepSeek,
    OpenRouter,
    Polza,
    AiTunnel,
    ProxyApi,
    VseGpt,
    Ollama,
    LmStudio,
    /// Any other server that speaks the language of OpenAI.
    Custom,
}

/// What is needed to use a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The official program, signed in to the user's account.
    Subscription,
    Key,
    /// Runs on this computer, so nothing leaves it.
    Local,
    /// An address, and a key if that server wants one.
    Custom,
}

impl Service {
    pub const ALL: [Self; 15] = [
        Self::Claude,
        Self::ChatGpt,
        Self::Gemini,
        Self::Anthropic,
        Self::OpenAi,
        Self::GoogleAi,
        Self::DeepSeek,
        Self::OpenRouter,
        Self::Polza,
        Self::AiTunnel,
        Self::ProxyApi,
        Self::VseGpt,
        Self::Ollama,
        Self::LmStudio,
        Self::Custom,
    ];

    pub fn kind(self) -> Kind {
        match self {
            Self::Claude | Self::ChatGpt | Self::Gemini => Kind::Subscription,
            Self::Ollama | Self::LmStudio => Kind::Local,
            Self::Custom => Kind::Custom,
            _ => Kind::Key,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude | Self::Anthropic => "Claude",
            Self::ChatGpt => "ChatGPT",
            Self::Gemini | Self::GoogleAi => "Gemini",
            Self::OpenAi => "OpenAI",
            Self::DeepSeek => "DeepSeek",
            Self::OpenRouter => "OpenRouter",
            Self::Polza => "polza.ai",
            Self::AiTunnel => "AITUNNEL",
            Self::ProxyApi => "ProxyAPI",
            Self::VseGpt => "VseGPT",
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::Custom => "OpenAI API",
        }
    }

    /// The official program of a subscription: its name for people, and the command.
    pub fn program(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Claude => Some(("Claude Code", "claude")),
            Self::ChatGpt => Some(("Codex", "codex")),
            Self::Gemini => Some(("Antigravity", "agy")),
            _ => None,
        }
    }

    /// What to run in a terminal to sign in: the program and its arguments. The full path, because the installers do
    /// not always tell the terminal where the program is.
    pub fn sign_in(self) -> Option<(PathBuf, &'static str)> {
        let arguments = match self {
            Self::Claude => "auth login",
            Self::ChatGpt => "login",
            // It asks by itself when it is started.
            _ => "",
        };
        Some((program::find(self.program()?.1)?, arguments))
    }

    /// Where to get the program, or a key.
    pub fn website(self) -> Option<&'static str> {
        Some(match self {
            Self::Claude => "https://code.claude.com/docs/en/setup",
            Self::ChatGpt => "https://developers.openai.com/codex/cli",
            Self::Gemini => "https://antigravity.google/docs/cli",
            Self::Anthropic => "https://platform.claude.com/settings/keys",
            Self::OpenAi => "https://platform.openai.com/api-keys",
            Self::GoogleAi => "https://aistudio.google.com/apikey",
            Self::DeepSeek => "https://platform.deepseek.com/api_keys",
            Self::OpenRouter => "https://openrouter.ai/settings/keys",
            Self::Polza => "https://polza.ai",
            Self::AiTunnel => "https://aitunnel.ru",
            Self::ProxyApi => "https://proxyapi.ru",
            Self::VseGpt => "https://vsegpt.ru",
            Self::Ollama => "https://ollama.com",
            Self::LmStudio => "https://lmstudio.ai",
            Self::Custom => return None,
        })
    }

    pub fn address(self) -> Option<&'static str> {
        Some(match self {
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::GoogleAi => "https://generativelanguage.googleapis.com/v1beta/openai",
            Self::DeepSeek => "https://api.deepseek.com/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::Polza => "https://api.polza.ai/api/v1",
            Self::AiTunnel => "https://api.aitunnel.ru/v1",
            Self::ProxyApi => "https://api.proxyapi.ru/openai/v1",
            Self::VseGpt => "https://api.vsegpt.ru/v1",
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::LmStudio => "http://127.0.0.1:1234/v1",
            Self::Claude | Self::ChatGpt | Self::Gemini | Self::Custom => return None,
        })
    }

    /// The model to begin with. The other services have too many to guess, so the user picks one from their list.
    pub fn default_model(self) -> Option<&'static str> {
        match self {
            // Claude Code turns the short name into the newest version.
            Self::Claude => Some("opus"),
            Self::Anthropic => Some("claude-opus-5-5"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings name the chosen service like this, and its key is kept under the same name in the password store.
    /// A name that changes loses both for everybody who has used that service.
    #[test]
    fn the_names_under_which_services_are_remembered_never_change() {
        let names = [
            "claude",
            "chat-gpt",
            "gemini",
            "anthropic",
            "open-ai",
            "google-ai",
            "deep-seek",
            "open-router",
            "polza",
            "ai-tunnel",
            "proxy-api",
            "vse-gpt",
            "ollama",
            "lm-studio",
            "custom",
        ];
        for (service, name) in Service::ALL.into_iter().zip(names) {
            assert_eq!(serde_json::to_value(service).unwrap(), name);
            assert_eq!(serde_json::from_value::<Service>(name.into()).unwrap(), service);
        }
    }

    #[test]
    fn every_service_is_in_the_list_and_has_what_its_kind_needs() {
        // Stops compiling when a service is added above and forgotten here, and fails when it is not in `ALL`.
        let place = |service| match service {
            Service::Claude => 0,
            Service::ChatGpt => 1,
            Service::Gemini => 2,
            Service::Anthropic => 3,
            Service::OpenAi => 4,
            Service::GoogleAi => 5,
            Service::DeepSeek => 6,
            Service::OpenRouter => 7,
            Service::Polza => 8,
            Service::AiTunnel => 9,
            Service::ProxyApi => 10,
            Service::VseGpt => 11,
            Service::Ollama => 12,
            Service::LmStudio => 13,
            Service::Custom => 14,
        };
        assert_eq!(Service::ALL.map(place), std::array::from_fn(|place| place));

        for service in Service::ALL {
            let (program, address, website) = (service.program(), service.address(), service.website());
            assert!(!service.name().is_empty());
            match service.kind() {
                Kind::Subscription => {
                    assert!(program.is_some() && address.is_none() && website.is_some(), "{service:?}")
                }
                Kind::Key => {
                    let address = address.unwrap_or_else(|| panic!("{service:?} has no address"));
                    assert!(address.starts_with("https://") && !address.ends_with('/'), "{address}");
                    assert!(website.is_some_and(|website| website.starts_with("https://")), "{service:?}");
                    assert!(program.is_none() && service.sign_in().is_none(), "{service:?}");
                }
                // On this computer, so that nothing leaves it.
                Kind::Local => {
                    assert!(address.is_some_and(|address| address.starts_with("http://127.0.0.1:")), "{service:?}");
                    assert!(program.is_none() && website.is_some(), "{service:?}");
                }
                Kind::Custom => assert!(program.is_none() && address.is_none() && website.is_none(), "{service:?}"),
            }
        }
    }
}
