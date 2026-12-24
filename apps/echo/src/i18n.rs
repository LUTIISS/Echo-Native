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

    /// A length of time in the words of this language: "31 мин 32 с", "45 мин" or "12 с". From an hour on the
    /// seconds are left out.
    pub fn length(self, seconds: f64) -> String {
        let t = self.strings();
        let total = seconds.max(0.0).round() as u64;
        let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
        let parts = [
            (hours, &t.unit_hours),
            (minutes, &t.unit_minutes),
            (if hours > 0 { 0 } else { seconds }, &t.unit_seconds),
        ];
        let said: Vec<String> =
            parts.iter().filter(|(amount, _)| *amount > 0).map(|(amount, unit)| format!("{amount} {unit}")).collect();
        if said.is_empty() { format!("0 {}", t.unit_seconds) } else { said.join(" ") }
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

        #[cfg(test)]
        impl Strings {
            /// All of them with their names, for tests that have to look at every single one.
            fn each(&self) -> Vec<(&'static str, &str)> {
                vec![$((stringify!($key), self.$key.as_str())),*]
            }
        }
    };
}

strings! {
    app_name, queued, failed, search_placeholder,
    filter_all, filter_today, filter_yesterday, filter7d, filter30d,
    select, selected, no_transcriptions, drop_or_click, no_results, rename, delete,
    delete_transcription, delete_n_transcriptions, delete_confirm_single, delete_confirm_batch,
    delete_folder, delete_folder_confirm, cancel, cancel_transcription, cancel_transcription_confirm, keep_going,
    drop_title, drop_subtitle, files_not_supported, files_skipped, unsupported_format,
    waiting_in_queue, preparing, queued_status, transcribing, queued_hint, transcribing_hint, remaining,
    processed_in, speed, characters,
    media_not_available, audio_error, copy, copied, mute, unmute, try_again, failed_hint, choose_another_file,
    settings_title, general_section, storage_section, system_section, about_section,
    interface_language, transcription_language, transcripts_and_media, reveal_in_file_manager, change, storage_used,
    acceleration_mode, acceleration_gpu, acceleration_cpu, third_party_software, version,
    folders, sessions, all_records, new_folder, create_subfolder, open_in_file_manager, move_to_folder,
    tags, new_tag, remove_tag, delete_tag_confirm,
    sort_by, sort_by_date, sort_by_name, sort_by_duration, sort_by_language,
    close_warning_title, close_warning_message, close_warning_detail, quit_anyway,
    // Recording calls: new in the native app.
    record_title, record_hint, call_sound, whole_system, playing_now, microphone, microphone_default,
    do_not_record, start_recording, stop_recording, recording, ask_consent, speaker_me, speaker_others, call_name,
    call_silent, microphone_silent, microphone_denied, track_lost, open_system_settings, recording_failed, recording_lost, allow_in_dialog,
    no_transcript_yet, no_transcript_hint, transcribe, nothing_heard, tools_missing, whisper_model, model, found, not_found,
    opening_library, opening_hint, library_closed, show_log, log_file,
    download_model, download_hint, downloading_model, checking_model, model_needed, model_on_its_way,
    download_failed, download_no_connection, download_refused, download_no_room, download_damaged,
    // The first steps on a new computer.
    steps_title, steps_subtitle, steps_model, steps_model_hint, steps_model_ready, steps_download,
    steps_sound, steps_sound_hint, steps_sound_check, steps_sound_checking, steps_sound_both, steps_sound_no_call,
    steps_sound_no_microphone, steps_sound_nothing, steps_ai, steps_ai_hint, steps_ai_connected, steps_done,
    steps_open,
    live_text_needs_model,
    speech_detection, show_in_finder, hide_sidebar, show_sidebar, open_library, light_mode, dark_mode, settings,
    wider_video, narrower_video, back10, forward10, play, pause, position, volume, auto_detect, close, clear_search, user,
    // Language models: new in the native app.
    ai_section, ai_service, ai_none, ai_subscription, ai_by_key, ai_local, ai_own_server,
    ai_key, ai_key_saved, ai_address, ai_checking, ai_connected, ai_sign_in, ai_install, ai_get_key, ai_check_again,
    ai_not_installed, ai_signed_out, ai_no_key, ai_wrong_key, ai_no_address, ai_no_model, ai_unreachable,
    ai_start_program, ai_ended, ai_empty, ai_hints_model, ai_summary_model, ai_auto_hints, ai_auto_summary, ai_choose_model,
    ai_find_model, ai_privacy, ai_privacy_local, save, live_text, project, no_project, live_loading, live_listening,
    live_behind, live_failed, hints, hint_now, hints_empty, hints_manual, hints_no_ai, connect_ai, auto_hints,
    auto_hints_hint, what_to_say, ask_in_call, earlier, send, copy_hint, stop, on_top, not_on_top,
    // The search inside a recording, and the line about the recording under its tabs.
    find_in_recording, find_count, find_none, find_next, find_previous, unit_hours, unit_minutes, unit_seconds,
    words_count,
    tab_text, tab_summary, tab_questions, summary_title, summary_hint, make_summary, writing_summary, reading_part,
    write_again, ask_about_recording, questions_title, questions_hint, suggest_tasks, suggest_open, suggest_letter,
    hint_at, refining_text, project_menu, project_about, project_about_hint, documents, documents_hint,
    add_files, add_folder, remove_document, reading_documents, documents_read, documents_unread, done,
    menu_hide, menu_hide_others, menu_show_all, menu_quit, menu_window, menu_minimize,
    // What a recording can be saved as, and what is said when the file is there or is not.
    export, export_text, export_timed, export_subtitles, export_summary, export_saved, export_failed,
    // The memory of a project, or of a folder that is none: the switch of a recording, what it means, and the mark
    // in the list.
    project_memory, project_memory_hint, project_memory_waits, folder_memory_hint, folder_memory_waits, in_memory,
    // The frame of the window: its modes, where they are chosen, and the strip of a call that goes on meanwhile.
    mode_records, mode_live, mode_media, navigation, navigation_left, navigation_top, call_running, not_during_call,
    choose_recording, drop_anywhere, in_work, all_files, choose_file,
    // The project chooser: the folder whose recordings are listed, with what lies in each.
    choose_project, find_project, documents_count, no_documents, recordings_count, no_recordings, in_memory_count,
    all_in_memory, connect_documents, choose_folder_first, folder_actions, back,
    // The row under the head of the hints: which model writes them, and what it knows besides the call.
    hints_model, models_loading, knows, knows_both, knows_only_call, calls_count, project_knowledge,
    // The control bar of a call: its buttons, its handle, what it says before the first hint, and the switches
    // that ask the system to keep it and the window of Echo out of a shared screen.
    bar_expand, bar_collapse, bar_expand_news, bar_handle, bar_empty, bar_empty_key, hide_from_sharing,
    bar_shown_anyway, screen_sharing, hide_bar, hide_window, stop_call,
    // The microphone of the whole system during a call, what the recording goes on with, the question about a
    // microphone that was left off, and the keys that work in any program.
    mute_all, unmute_microphone, mute_missing, no_microphone, muted_by_volume, muted_again, mute_failed,
    unmute_failed, choose_microphone_failed, source_change_failed, microphone_change_failed, microphone_for_all,
    microphone_left_off, microphone_left_off_text, leave_muted, unmute_now,
    keys_section, keys_anywhere, key_hint, key_record, key_microphone, key_bar, key_taken,
    // The overview: what the recordings add up to, and the tasks that their summaries leave open. The names of the
    // days and of the months are lists, from Monday and from January, with a bar between two names.
    mode_overview, named_value, period_week, period_month, period_all,
    overview_recordings, overview_calls_among, overview_no_calls, overview_change_week, overview_change_month,
    overview_same_week, overview_same_month, overview_time, overview_average,
    overview_i_speak, overview_share_calls, overview_no_sides, overview_i_speak_share,
    overview_open_tasks, overview_tasks_from, overview_all_time, overview_no_summaries,
    overview_by_days, overview_by_months, overview_months_cut, overview_unsplit, overview_unsplit_hint,
    overview_nothing, overview_day, overview_month, weekdays_short, months, months_in_dates, months_short,
    overview_by_projects, overview_no_folder, overview_show_in_records, overview_open_recording, overview_more_tasks,
    overview_tasks_wait, overview_tasks_need_ai, overview_no_open_tasks, overview_all_done,
    overview_no_tasks_in_summaries, overview_empty_title, overview_empty_folder, overview_empty_hint,
    overview_record_call, overview_none_in_period, overview_none_hint, overview_show_all_time, overview_counting,
    // Hints that come by themselves, and a call whose text is there before its sound.
    bar_listening, hints_looking, sound_on_its_way,
    // The chat about a project, and the model that writes answers.
    mode_chat, chat_new, chat_new_title, chat_new_text, chat_new_action, chat_ask_folder, chat_ask_all,
    chat_empty_hint, chat_suggest_decided, chat_suggest_tasks, chat_suggest_prepare, chat_needs_ai,
    chat_knows_nothing, chat_searches, chat_stop, chat_from, chat_open_source, answers_model, ai_answers_model,
    // Dictation: what its bubble above the Dock says, and why a dictation did not begin or did not arrive.
    dictation_waiting, dictation_opening, dictation_listening, dictation_writing, dictation_inserted,
    dictation_copied, dictation_call, dictation_memory, dictation_model, dictation_microphone, dictation_nothing,
    dictation_silence, dictation_recognition, dictation_typing, dictation_clipboard,
    // Dictation in the window: its mode, what is missing for it, its history, its section in the settings, and
    // its key among the keys of the whole computer.
    mode_dictation, dictation_enabled, dictation_about, dictation_how_twice, dictation_how_hold, dictation_turn_on,
    dictation_idle, dictation_try, dictation_try_hint, dictation_needs_model, dictation_open_mode,
    dictation_low_memory, dictation_permission_title, dictation_no_gesture, dictation_use_keys, dictation_no_typing,
    dictation_ask, dictation_history, dictation_history_empty, dictation_was_inserted, dictation_was_copied,
    dictation_was_kept, dictation_clear, dictation_clear_title, dictation_clear_text, dictation_gesture,
    dictation_twice, dictation_hold, key_right, key_globe, dictation_paste, dictation_strip, dictation_like_calls,
    key_dictation,
    // The analysis of a call: the tab of a recording with its states, the switch, and the card of the overview.
    tab_analysis, analysis_score, analysis_calm, analysis_working, analysis_tense, analysis_estimate, analysis_out_of,
    analysis_made_of, analysis_part_tension, analysis_part_objections, analysis_part_interruptions,
    analysis_part_relief, analysis_agreements, analysis_total, analysis_nothing_added, analysis_timeline,
    analysis_moments, analysis_kind_tension, analysis_kind_objection, analysis_kind_relief, analysis_kind_agreement,
    analysis_weight_slight, analysis_weight_clear, analysis_weight_strong, analysis_no_moments,
    analysis_no_moments_hint, analysis_unfound, analysis_lost, analysis_again, analysis_start, analysis_none,
    analysis_none_hint, analysis_needs_ai, analysis_waits_for_text, analysis_after_text, analysis_reading,
    analysis_score_waits, analysis_unreadable, analysis_how, analysis_i_cut, analysis_they_cut, analysis_monologue,
    analysis_monologue_at, analysis_pace, analysis_pace_unknown, analysis_pause, analysis_pause_note,
    analysis_pause_unknown, analysis_one_side, analysis_file, analysis_play_from, analysis_show_in_text,
    ai_auto_analysis, overview_tension_average, overview_tension_calls, overview_most_tense, overview_open_analysis,
    // The tour of the window: its row in the settings, the buttons of a card and its place among the stops, where
    // the tour is found again, and what each stop says.
    tour_title, tour_show, tour_place, tour_next, tour_skip, tour_start, tour_again,
    tour_project, tour_live, tour_bar_title, tour_bar, tour_bar_keys, tour_bar_keys_off,
    tour_key_record, tour_key_hint, tour_key_bar, tour_records, tour_media, tour_both, tour_overview_chat,
    tour_dictation_twice, tour_dictation_hold,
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
            assert!(!language.strings().mode_live.is_empty());
        }
        assert_eq!(Language::from_code("ru-RU"), Some(Language::Russian));
        assert_eq!(Language::from_code("pt_BR"), None);
    }

    /// The places that are filled in later: `{name}`, and `{plural}` with the number of its forms.
    fn places(text: &str) -> Vec<String> {
        let mut places: Vec<String> = text
            .split('{')
            .skip(1)
            .filter_map(|rest| rest.split_once('}'))
            .map(|(name, _)| match name.strip_prefix("plural:") {
                Some(forms) => format!("plural of {}", forms.split('|').count()),
                None => name.to_owned(),
            })
            .collect();
        places.sort();
        places.dedup();
        places
    }

    /// A translation that has lost `{name}` would show a sentence with a hole, and one with a place of its own would
    /// show the braces.
    #[test]
    fn every_translation_says_the_same_as_the_english_one() {
        let english = Language::English.strings().each();
        for (language, code, _) in Language::ALL {
            for ((key, text), (_, original)) in language.strings().each().into_iter().zip(&english) {
                assert!(!text.trim().is_empty(), "{code}.{key} is empty");
                assert_eq!(text.trim(), text, "{code}.{key} begins or ends with a space");
                let names =
                    |text| places(text).into_iter().filter(|place| !place.starts_with("plural")).collect::<Vec<_>>();
                assert_eq!(names(text), names(original), "{code}.{key}: {text:?} and {original:?}");
                let forms = if language == Language::Russian { "plural of 3" } else { "plural of 2" };
                for place in places(text).iter().filter(|place| place.starts_with("plural")) {
                    assert_eq!(place, forms, "{code}.{key}: {text:?}");
                }
                // Whatever is filled in, no brace is left over.
                let values: Vec<(String, &str)> = names(text).into_iter().map(|name| (name, "7")).collect();
                let values: Vec<(&str, &str)> = values.iter().map(|(name, value)| (name.as_str(), *value)).collect();
                let filled = fill(text, &values);
                assert!(!filled.contains(['{', '}']), "{code}.{key}: {filled:?}");
            }
        }
    }

    /// Echo brings its own fonts along. A letter that they lack shows up as an empty box on a computer whose own
    /// fonts cannot help out.
    #[test]
    fn the_fonts_of_echo_have_every_letter_of_its_texts() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // One frame, so that the fonts are loaded. Its pictures are of no use to anybody here.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let fonts = [
            crate::theme::font(14.0, crate::theme::Weight::Regular),
            crate::theme::mono(12.0, crate::theme::Weight::Regular),
        ];
        for (language, code, _) in Language::ALL {
            for (key, text) in language.strings().each() {
                for font in &fonts {
                    let missing: String =
                        text.chars().filter(|letter| !ctx.fonts_mut(|fonts| fonts.has_glyph(font, *letter))).collect();
                    assert!(missing.is_empty(), "{code}.{key}: nothing can draw {missing:?} of {text:?} in {font:?}");
                }
            }
        }
        // The names of languages are written the way their speakers write them, and three of them need the fonts of
        // the system. That is known, and it is why this list is short.
        let names = Language::ALL.iter().map(|(.., name)| *name).chain(SPOKEN.iter().map(|(_, name)| *name));
        let regular = &fonts[0];
        let foreign: Vec<&str> = names.filter(|name| !ctx.fonts_mut(|fonts| fonts.has_glyphs(regular, name))).collect();
        assert_eq!(foreign, ["日本語", "中文", "한국어"]);
    }

    #[test]
    fn a_language_is_found_by_whatever_the_system_calls_it() {
        for (code, language) in [
            ("ru", Language::Russian),
            ("ru-RU", Language::Russian),
            ("RU_ru", Language::Russian),
            ("de-AT", Language::German),
            ("fr_CA.UTF-8", Language::French),
            ("en-GB", Language::English),
        ] {
            assert_eq!(Language::from_code(code), Some(language), "{code}");
        }
        for unknown in ["", "r", "я", "ёж", "uk-UA", "zh-Hans", "C", "POSIX"] {
            assert_eq!(Language::from_code(unknown), None, "{unknown}");
        }
        for (language, code, _) in Language::ALL {
            assert_eq!(Language::from_code(language.code()), Some(language), "{code}");
        }
    }

    /// The name of a call becomes the name of a folder and of a file, on Windows too.
    #[test]
    fn the_date_in_the_name_of_a_call_can_be_a_file_name() {
        let time: jiff::ZonedDateTime = "2026-12-23T09:05:00[Europe/Moscow]".parse().unwrap();
        for (language, code, _) in Language::ALL {
            let date = language.file_date(&time);
            assert!(!date.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']), "{code}: {date}");
            assert!(!date.ends_with(['.', ' ']), "{code}: {date}");
            let name = fill(&language.strings().call_name, &[("date", &date)]);
            assert!(name.contains("09.05"), "{code}: {name}");
        }
        assert_eq!(Language::Russian.file_date(&time), "23.12.2026 09.05");
        assert_eq!(Language::English.file_date(&time), "2026-12-23 09.05");
    }

    #[test]
    fn a_length_of_time_is_said_in_the_words_of_the_language() {
        let said = |seconds: f64| Language::Russian.length(seconds);
        assert_eq!(
            [said(1892.0), said(2700.0), said(12.4), said(5340.0), said(7200.0)],
            ["31 мин 32 с", "45 мин", "12 с", "1 ч 29 мин", "2 ч"]
        );
        // Rounding must not produce "1 мин 60 с", and an hour does not count its seconds.
        assert_eq!([said(119.7), said(3599.6), said(3659.0)], ["2 мин", "1 ч", "1 ч"]);
        for nothing in [0.0, 0.4, -5.0, f64::NAN] {
            assert_eq!(said(nothing), "0 с", "{nothing}");
        }
        assert_eq!(Language::English.length(1892.0), "31 min 32 s");
        assert_eq!(Language::German.length(5340.0), "1 h 29 min");
        assert_eq!(Language::French.length(74.0), "1 min 14 s");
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
        let files = |n: u64| fill("{n} {plural:файл|файла|файлов}", &[("n", &n.to_string())]);
        for (n, form) in [(0, "файлов"), (2, "файла"), (5, "файлов"), (12, "файлов"), (21, "файл"), (22, "файла")]
        {
            assert!(files(n).ends_with(form), "{}", files(n));
        }
        for n in [101, 111, 112, 1001, 1_000_000] {
            let form = if n % 100 == 1 || n == 1001 { "файл" } else { "файлов" };
            assert_eq!(files(n), format!("{n} {form}"));
        }
        for (language, words) in [
            (Language::Russian, ["1 слово", "173 слова", "977 слов", "11 слов"]),
            (Language::English, ["1 word", "173 words", "977 words", "11 words"]),
            (Language::German, ["1 Wort", "173 Wörter", "977 Wörter", "11 Wörter"]),
            (Language::French, ["1 mot", "173 mots", "977 mots", "11 mots"]),
        ] {
            let counted = ["1", "173", "977", "11"].map(|n| fill(&language.strings().words_count, &[("n", n)]));
            assert_eq!(counted, words);
        }
        // A text that was cut off, and a number that is none, leave a readable rest.
        assert_eq!(fill("{n} {plural:file|files", &[("n", "2")]), "2 {plural:file|files");
        assert_eq!(fill("{plural:one}", &[("n", "x")]), "one");
        assert_eq!(fill("", &[]), "");
    }
}
