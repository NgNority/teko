//! Owning the clipboard of X11: other apps ask for one form at a time, and are
//! answered from a thread of its own. A large answer goes in pieces, each sent
//! when the app has taken the last.

use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, CreateWindowAux, EventMask, PropMode,
    Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Window,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        INCR,
    }
}

/// The most that goes in one piece.
const PIECE: usize = 256 * 1024;
/// Pieces still being sent that are kept, for apps that stop asking.
const UNFINISHED: usize = 16;

/// What is offered, by the atom of its form.
type Offer = Vec<(Atom, Arc<Vec<u8>>)>;

pub struct Owner {
    conn: Arc<RustConnection>,
    window: Window,
    clipboard: Atom,
    offer: Arc<Mutex<Offer>>,
}

fn said(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn lock(offer: &Mutex<Offer>) -> MutexGuard<'_, Offer> {
    offer.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl Owner {
    pub fn start() -> Result<Self, String> {
        let (conn, screen) = x11rb::connect(None).map_err(said)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn).map_err(said)?.reply().map_err(said)?;
        // Never shown. A selection belongs to a window.
        let window = conn
            .generate_id()
            .map_err(|error: ReplyOrIdError| said(error))?;
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .map_err(said)?;
        conn.flush().map_err(said)?;

        let conn = Arc::new(conn);
        let offer: Arc<Mutex<Offer>> = Arc::default();
        let server = Server {
            conn: Arc::clone(&conn),
            atoms,
            offer: Arc::clone(&offer),
            sending: Vec::new(),
            piece: PIECE.min(conn.maximum_request_bytes() - 64),
        };
        thread::Builder::new()
            .name("clipboard".to_owned())
            .spawn(move || server.run())
            .map_err(said)?;
        Ok(Self {
            conn,
            window,
            clipboard: atoms.CLIPBOARD,
            offer,
        })
    }

    pub fn put(&self, forms: Vec<(&str, Vec<u8>)>) -> Result<(), String> {
        let mut offer = Vec::with_capacity(forms.len());
        for (name, data) in forms {
            let atom = self
                .conn
                .intern_atom(false, name.as_bytes())
                .map_err(said)?
                .reply()
                .map_err(said)?
                .atom;
            offer.push((atom, Arc::new(data)));
        }
        *lock(&self.offer) = offer;
        self.conn
            .set_selection_owner(self.window, self.clipboard, x11rb::CURRENT_TIME)
            .map_err(said)?;
        let owner = self
            .conn
            .get_selection_owner(self.clipboard)
            .map_err(said)?
            .reply()
            .map_err(said)?
            .owner;
        if owner == self.window {
            Ok(())
        } else {
            Err("another app keeps the clipboard".to_owned())
        }
    }
}

/// An answer that is going in pieces.
struct Sending {
    to: Window,
    property: Atom,
    form: Atom,
    data: Arc<Vec<u8>>,
    sent: usize,
}

struct Server {
    conn: Arc<RustConnection>,
    atoms: Atoms,
    offer: Arc<Mutex<Offer>>,
    sending: Vec<Sending>,
    piece: usize,
}

impl Server {
    fn run(mut self) {
        // Ends with the connection. An app that has gone is an error here, which
        // is passed over.
        while let Ok(event) = self.conn.wait_for_event() {
            let answered = match event {
                Event::SelectionRequest(request) => self.answer(request),
                Event::PropertyNotify(change) if change.state == Property::DELETE => {
                    self.go_on(change.window, change.atom)
                }
                // Another app has the clipboard now.
                Event::SelectionClear(_) => {
                    lock(&self.offer).clear();
                    Ok(())
                }
                _ => Ok(()),
            };
            if answered.is_err() || self.conn.flush().is_err() {
                return;
            }
        }
    }

    fn answer(
        &mut self,
        request: SelectionRequestEvent,
    ) -> Result<(), x11rb::errors::ConnectionError> {
        // Old apps name no property.
        let property = if request.property == x11rb::NONE {
            request.target
        } else {
            request.property
        };
        let offer = lock(&self.offer).clone();
        let data = offer.iter().find(|(form, _)| *form == request.target);
        let mut answered = property;
        if request.target == self.atoms.TARGETS {
            let mut forms = vec![self.atoms.TARGETS];
            forms.extend(offer.iter().map(|(form, _)| *form));
            self.conn.change_property32(
                PropMode::REPLACE,
                request.requestor,
                property,
                AtomEnum::ATOM,
                &forms,
            )?;
        } else if let Some((form, data)) = data {
            if data.len() <= self.piece {
                self.conn.change_property8(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    *form,
                    data,
                )?;
            } else {
                // To hear when each piece has been taken.
                let watch = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
                self.conn
                    .change_window_attributes(request.requestor, &watch)?;
                self.conn.change_property32(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    self.atoms.INCR,
                    &[u32::try_from(data.len()).unwrap_or(u32::MAX)],
                )?;
                self.sending
                    .retain(|each| (each.to, each.property) != (request.requestor, property));
                if self.sending.len() >= UNFINISHED {
                    self.sending.remove(0);
                }
                self.sending.push(Sending {
                    to: request.requestor,
                    property,
                    form: *form,
                    data: Arc::clone(data),
                    sent: 0,
                });
            }
        } else {
            answered = x11rb::NONE;
        }
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: answered,
        };
        self.conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
        Ok(())
    }

    /// The next piece, now that the last was taken. An empty one ends it.
    fn go_on(&mut self, to: Window, property: Atom) -> Result<(), x11rb::errors::ConnectionError> {
        let found = self
            .sending
            .iter()
            .position(|each| (each.to, each.property) == (to, property));
        let Some(place) = found else {
            return Ok(());
        };
        let each = &mut self.sending[place];
        let end = (each.sent + self.piece).min(each.data.len());
        let piece = &each.data[each.sent..end];
        self.conn
            .change_property8(PropMode::REPLACE, to, property, each.form, piece)?;
        if piece.is_empty() {
            self.sending.remove(place);
        } else {
            each.sent = end;
        }
        Ok(())
    }
}
