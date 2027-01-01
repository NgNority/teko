//! The places visited, for going back and forward through them as in a browser:
//! each search, and each picture shown large.

use std::path::{Path, PathBuf};

use eframe::egui::os::OperatingSystem;
use eframe::egui::{self, Event, Key, Modifiers};

/// The most that are kept.
const MOST: usize = 200;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// What was searched for. Empty for all the pictures.
    pub search: String,
    /// The picture shown large, if not the grid.
    pub picture: Option<PathBuf>,
    /// How far down the grid of this search was scrolled.
    pub scroll: f32,
}

pub struct Places {
    /// Never empty. One with a picture comes right after the grid of its
    /// search.
    entries: Vec<Place>,
    /// Where we are among them.
    at: usize,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            entries: vec![Place::default()],
            at: 0,
        }
    }
}

impl Places {
    /// Takes note of what is on screen: `search`, and `picture` if one is shown
    /// large. `scroll` is where the grid is.
    pub fn visit(&mut self, search: &str, picture: Option<&Path>, scroll: f32) {
        let current = &mut self.entries[self.at];
        let same = current.search == search;
        match picture {
            None if same && current.picture.is_none() => current.scroll = scroll,
            // Closing a picture goes back, so that forward opens it again.
            None if same => self.at -= 1,
            None => self.push(Place {
                search: search.to_owned(),
                picture: None,
                scroll,
            }),
            // The arrows change which picture is there, not the place.
            Some(picture) if same && current.picture.is_some() => {
                if current.picture.as_deref() != Some(picture) {
                    current.picture = Some(picture.to_owned());
                }
            }
            Some(picture) => {
                // Back from a picture is the grid of its search.
                if !same {
                    self.visit(search, None, scroll);
                }
                self.push(Place {
                    search: search.to_owned(),
                    picture: Some(picture.to_owned()),
                    scroll: self.entries[self.at].scroll,
                });
            }
        }
    }

    /// Goes to `place` from here, which forgets the way forward.
    fn push(&mut self, place: Place) {
        self.entries.truncate(self.at + 1);
        self.entries.push(place);
        if self.entries.len() > MOST {
            self.entries.remove(0);
            while self.entries[0].picture.is_some() {
                self.entries.remove(0);
            }
        }
        self.at = self.entries.len() - 1;
    }

    /// Returns whether there was anywhere to go.
    pub fn go(&mut self, way: Way) -> bool {
        let to = match way {
            Way::Back => self.at.checked_sub(1),
            Way::Forward => Some(self.at + 1).filter(|&to| to < self.entries.len()),
        };
        self.at = to.unwrap_or(self.at);
        to.is_some()
    }

    pub fn current(&self) -> &Place {
        &self.entries[self.at]
    }

    /// Drops the current place, whose picture is gone, for the grid before it.
    pub fn forget_picture(&mut self) {
        if self.entries[self.at].picture.is_some() {
            self.entries.remove(self.at);
            self.at -= 1;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Back,
    Forward,
}

/// Takes the keys for going back and forward out of the input, so that nothing
/// else moves by them: Cmd with `[`, `]` or a side arrow on a Mac, and
/// elsewhere Ctrl with `[` or `]` and Alt with an arrow. In a text box the
/// arrows are left for the cursor.
pub fn keys(ctx: &egui::Context) -> Vec<Way> {
    let mac = ctx.os() == OperatingSystem::Mac;
    let typing = ctx.text_edit_focused();
    let mut ways = Vec::new();
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = *event
            else {
                return true;
            };
            let way = way(key, modifiers, mac, typing);
            ways.extend(way);
            way.is_none()
        });
    });
    ways
}

fn way(key: Key, modifiers: Modifiers, mac: bool, typing: bool) -> Option<Way> {
    let Modifiers {
        alt,
        ctrl,
        shift,
        command,
        ..
    } = modifiers;
    if shift {
        return None;
    }
    let arrows = !typing
        && if mac {
            command && !alt && !ctrl
        } else {
            alt && !ctrl && !command
        };
    // Not with Alt, as AltGr types brackets on some keyboards.
    let brackets = command && !alt;
    match key {
        Key::ArrowLeft if arrows => Some(Way::Back),
        Key::ArrowRight if arrows => Some(Way::Forward),
        Key::OpenBracket if brackets => Some(Way::Back),
        Key::CloseBracket if brackets => Some(Way::Forward),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
