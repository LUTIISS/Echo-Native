//! The menu at the top of the screen of a Mac.
//!
//! The one that would be there by itself ends the program at once on Cmd+Q, even in the middle of a call. This one only
//! closes the window, and then Echo asks first.

use std::sync::Arc;

use egui::{Context, ViewportCommand};
use muda::accelerator::{Accelerator, CMD_OR_CTRL, Code};
use muda::{MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

use crate::i18n::Language;

const QUIT: &str = "quit";

pub struct Menu {
    language: Language,
    #[expect(dead_code, reason = "keeps the menu on the screen")]
    menu: muda::Menu,
}

impl Menu {
    /// Has to be called on the interface thread, once the app is running.
    pub fn new(ctx: &Context, language: Language) -> muda::Result<Self> {
        let t = language.strings();
        let quit = Accelerator::new(CMD_OR_CTRL, Code::KeyQ);
        let echo = Submenu::with_items(
            "Echo",
            true,
            &[
                &PredefinedMenuItem::hide(Some(&t.menu_hide)),
                &PredefinedMenuItem::hide_others(Some(&t.menu_hide_others)),
                &PredefinedMenuItem::show_all(Some(&t.menu_show_all)),
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id(QUIT, &t.menu_quit, true, Some(quit)),
            ],
        )?;
        let window =
            Submenu::with_items(&t.menu_window, true, &[&PredefinedMenuItem::minimize(Some(&t.menu_minimize))])?;
        let menu = muda::Menu::with_items(&[&echo, &window])?;
        menu.init_for_nsapp();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id() == QUIT {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        })));
        Ok(Self { language, menu })
    }

    /// The language can be changed while Echo is running.
    pub fn follow(&mut self, ctx: &Context, language: Language) {
        if self.language != language {
            match Self::new(ctx, language) {
                Ok(menu) => *self = menu,
                Err(error) => log::warn!("the menu stays as it was: {error}"),
            }
            self.language = language;
        }
    }
}
