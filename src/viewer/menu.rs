//! The menu that a right click on the picture opens, at the pointer: to copy
//! its file, to show that in the system's file manager, and on a video to have
//! videos loop or not.

use std::path::PathBuf;

use eframe::egui::{self, Event, Id, Key, PointerButton, Pos2, Response};

use super::Viewer;
use crate::copy::What;
use crate::picture_menu::{self, Outside};

/// What is for the window to do with the file on screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    Copy(PathBuf),
    /// Show it in the system's file manager.
    Reveal(PathBuf),
    /// Make videos go round, or stop at their end. This is the setting, so it
    /// is for all of them.
    Loop(bool),
}

impl Viewer {
    pub(super) fn copy(&mut self) {
        self.asked = Some(Asked::Copy(self.files[self.index].clone()));
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    /// While the menu is open, takes all keys and typed text, so that none
    /// zoom, rate or change the picture. Esc closes it, and the keys for
    /// copying do what its line does. Call before anything else reads them.
    pub fn menu_keys(&mut self, ctx: &egui::Context) {
        if self.menu.is_none() {
            return;
        }
        let (mut close, mut copy) = (false, false);
        ctx.input_mut(|input| {
            input.events.retain(|event| match *event {
                Event::Key {
                    key, pressed: true, ..
                } => {
                    close |= key == Key::Escape;
                    false
                }
                Event::Copy => {
                    copy = true;
                    false
                }
                Event::Text(_) | Event::Paste(_) | Event::Cut => false,
                _ => true,
            });
        });
        if copy {
            self.copy();
        }
        if copy || close {
            self.close_menu();
            ctx.request_repaint();
        }
    }

    fn open_menu(&mut self, ctx: &egui::Context, at: Pos2) {
        egui::Popup::close_all(ctx);
        // The keys for copying are for the picture again, not for a text box.
        ctx.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
        });
        self.menu = Some(at);
        ctx.request_repaint();
    }

    /// Opens the menu for a right click on `picture`, and draws it while it is
    /// open. A right click outside it moves it there if `over_picture`, and
    /// closes it if not.
    pub(super) fn menu(
        &mut self,
        ctx: &egui::Context,
        picture: &Response,
        over_picture: impl Fn(Pos2) -> bool,
    ) {
        let control = picture.clicked_by(PointerButton::Primary) && picture_menu::control_held(ctx);
        if (picture.secondary_clicked() || control)
            && let Some(at) = picture.interact_pointer_pos()
        {
            self.open_menu(ctx, at);
        }
        let Some(at) = self.menu else {
            return;
        };
        let id = Id::unique("menu on the picture shown large");
        let what = What::of([&self.files[self.index]]);
        let looping = self.looping;
        let modal = picture_menu::popup(ctx, id, at, |ui| {
            let lines = picture_menu::file_lines(ui, 1, what);
            let mut looped = false;
            if what == What::Videos {
                ui.separator();
                looped = picture_menu::tick(ui, "Loop video", looping).clicked();
            }
            (lines, looped)
        });
        let (lines, looped) = modal.inner;
        if looped {
            self.asked = Some(Asked::Loop(!looping));
            self.close_menu();
        } else if lines.copy {
            self.copy();
            self.close_menu();
        } else if lines.reveal {
            self.asked = Some(Asked::Reveal(self.files[self.index].clone()));
            self.close_menu();
        } else {
            match picture_menu::outside(ctx, &modal.backdrop_response) {
                Some(Outside::RightClick(at)) if over_picture(at) => self.open_menu(ctx, at),
                Some(_) => self.close_menu(),
                None => return,
            }
        }
        ctx.request_repaint();
    }
}
