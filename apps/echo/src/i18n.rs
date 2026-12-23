//! Interface texts in four languages. The files in `assets/i18n` come from the current app and keep its keys.

use std::sync::LazyLock;

use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Russian,
    German,
    French,
}

impl Language {
    pub const ALL: [(Self, &str, &str); 4] = [
        (Self::English, "en", "English"),
        (Self::Russian, "ru", "Русский"),
        (Self::German, "de", "Deutsch"),
        (Self::French, "fr", "Français"),
    ];

    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.get(..2)?.to_lowercase();
        Self::ALL.iter().find(|(_, c, _)| *c == code).map(|(language, ..)| *language)
    }

    pub fn code(self) -> &'static str {
        Self::ALL.iter().find(|(language, ..)| *language == self).map_or("en", |(_, code, _)| code)
    }

    /// The language of the system, or English.
    pub fn system() -> Self {
        sys_locale::get_locale().as_deref().and_then(Self::from_code).unwrap_or(Self::English)
    }

    pub fn strings(self) -> &'static Strings {
        static TABLES: LazyLock<[Strings; 4]> = LazyLock::new(|| {
            [
                include_str!("../../../assets/i18n/en.json"),
                include_str!("../../../assets/i18n/ru.json"),
                include_str!("../../../assets/i18n/de.json"),
                include_str!("../../../assets/i18n/fr.json"),
            ]
            // A test loads all four, so a missing key never reaches a user.
            .map(|json| serde_json::from_str(json).expect("the built-in texts are complete"))
        });
        &TABLES[self as usize]
    }

    /// A moment as part of a file name, so without slashes and colons.
    pub fn file_date(self, time: &jiff::ZonedDateTime) -> String {
        let date = match self {
            Self::English => time.strftime("%Y-%m-%d"),
            _ => time.strftime("%d.%m.%Y"),
        };
        format!("{date} {}", time.strftime("%H.%M"))
    }

    /// A date the way people in this language write it.
    pub fn date(self, date: jiff::civil::Date) -> String {
        let (day, month, year) = (date.day(), date.month(), date.year());
        match self {
            Self::English => format!("{month}/{day}/{year}"),
            Self::Russian => format!("{day:02}.{month:02}.{year}"),
            Self::German => format!("{day}.{month}.{year}"),
            Self::French => format!("{day:02}/{month:02}/{year}"),
        }
    }
}

/// Fills `{name}` places, and `{plural:one|few|many}` by the number in `n`.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let n: u64 = values.iter().find(|(key, _)| *key == "n").and_then(|(_, n)| n.parse().ok()).unwrap_or(0);
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        result.push_str(before);
        let Some((name, tail)) = after.split_once('}') else {
            result.push('{');
            rest = after;
            continue;
        };
        match name.strip_prefix("plural:") {
            Some(forms) => result.push_str(plural(forms, n)),
            None => match values.iter().find(|(key, _)| *key == name) {
                Some((_, value)) => result.push_str(value),
                None => result.push_str(&format!("{{{name}}}")),
            },
        }
        rest = tail;
    }
    result.push_str(rest);
    result
}

/// Two forms follow English rules, three follow Russian ones.
fn plural(forms: &str, n: u64) -> &str {
    let forms: Vec<&str> = forms.split('|').collect();
    match forms[..] {
        [one, _] if n == 1 => one,
        [_, many] => many,
        [one, few, many] => match (n % 10, n % 100) {
            (_, 11..=19) => many,
            (1, _) => one,
            (2..=4, _) => few,
            _ => many,
        },
        _ => forms.first().copied().unwrap_or_default(),
    }
}

macro_rules! strings {
    ($($key:ident),* $(,)?) => {
        /// Every text the interface uses, by its key in the JSON files.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub struct Strings { $(pub $key: String),* }
    };
}

strings! {
    app_name, new_transcription, queued, failed, search_placeholder,
    filter_all, filter_today, filter_yesterday, filter7d, filter30d,
    select, selected, no_transcriptions, drop_or_click, no_results, rename, delete,
    delete_transcription, delete_n_transcriptions, delete_confirm_single, delete_confirm_batch,
    delete_folder, delete_folder_confirm, cancel, cancel_transcription, cancel_transcription_confirm, keep_going,
    drop_title, drop_subtitle, files_not_supported, files_skipped, unsupported_format,
    waiting_in_queue, preparing, queued_status, transcribing, queued_hint, transcribing_hint, remaining,
    duration, processed_in, speed, words, characters,
    media_not_available, audio_error, copy, copied, export_txt, mute, unmute, try_again, failed_hint, choose_another_file,
    settings_title, general_section, storage_section, system_section, about_section,
    interface_language, transcription_language, transcripts_and_media, reveal_in_file_manager, change, storage_used,
    acceleration_mode, acceleration_gpu, acceleration_cpu, third_party_software, version,
    folders, sessions, all_records, new_folder, create_subfolder, open_in_file_manager, move_to_folder,
    tags, new_tag, remove_tag, delete_tag_confirm,
    sort_by, sort_by_date, sort_by_name, sort_by_duration, sort_by_language,
    close_warning_title, close_warning_message, close_warning_detail, quit_anyway,
    // Recording calls: new in the native app.
    record_call, record_title, record_hint, call_sound, whole_system, playing_now, microphone, microphone_default,
    do_not_record, start_recording, stop_recording, recording, ask_consent, speaker_me, speaker_others, call_name,
    call_silent, microphone_silent, microphone_denied, track_lost, open_system_settings, recording_failed, recording_lost, allow_in_dialog,
    no_transcript_yet, no_transcript_hint, transcribe, nothing_heard, tools_missing, whisper_model, model, found, not_found,
    opening_library, opening_hint, library_closed, show_log, log_file,
    download_model, download_hint, downloading_model, checking_model,
    speech_detection, show_in_finder, hide_sidebar, show_sidebar, open_library, light_mode, dark_mode, settings,
    expand, collapse, wider_video, narrower_video, back10, forward10, play, pause, position, volume, auto_detect, close, clear_search, user,
    // Language models: new in the native app.
    ai_section, ai_service, ai_none, ai_subscription, ai_by_key, ai_local, ai_own_server,
    ai_key, ai_key_saved, ai_address, ai_checking, ai_connected, ai_sign_in, ai_install, ai_get_key, ai_check_again,
    ai_not_installed, ai_signed_out, ai_no_key, ai_wrong_key, ai_no_address, ai_no_model, ai_unreachable,
    ai_start_program, ai_ended, ai_empty, ai_hints_model, ai_summary_model, ai_auto_hints, ai_auto_summary, ai_choose_model,
    ai_find_model, ai_privacy, ai_privacy_local, save, live_text, project, no_project, live_loading, live_listening,
    live_behind, live_failed, hints, hint_now, hints_empty, hints_manual, hints_no_ai, connect_ai, auto_hints,
    auto_hints_hint, what_to_say, ask_in_call, earlier, send, copy_hint, stop, on_top, not_on_top,
    tab_text, tab_summary, tab_questions, summary_title, summary_hint, make_summary, writing_summary, reading_part,
    write_again, ask_about_recording, questions_title, questions_hint, suggest_tasks, suggest_open, suggest_letter,
    hint_at, refining_text, export, project_menu, project_about, project_about_hint, documents, documents_hint,
    add_files, add_folder, remove_document, reading_documents, documents_read, documents_unread, done,
    menu_hide, menu_hide_others, menu_show_all, menu_quit, menu_window, menu_minimize,
}

/// Spoken languages offered for transcription, by Whisper's codes.
pub const SPOKEN: [(&str, &str); 10] = [
    ("en", "English"),
    ("ru", "Русский"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("ja", "日本語"),
    ("zh", "中文"),
    ("ko", "한국어"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_text() {
        for (language, ..) in Language::ALL {
            assert!(!language.strings().record_call.is_empty());
        }
        assert_eq!(Language::from_code("ru-RU"), Some(Language::Russian));
        assert_eq!(Language::from_code("pt_BR"), None);
    }

    #[test]
    fn numbers_choose_the_right_form() {
        let folders = |n: &str| fill("{n} {plural:папка|папки|папок}", &[("n", n)]);
        assert_eq!(
            [folders("1"), folders("3"), folders("11"), folders("25")],
            ["1 папка", "3 папки", "11 папок", "25 папок"]
        );
        assert_eq!(fill("{n} {plural:file|files}", &[("n", "1")]), "1 file");
        // A name may contain braces of its own.
        assert_eq!(fill("\"{name}\" {x}", &[("name", "a{b}")]), "\"a{b}\" {x}");
    }
}
