//! A key row's wire form (ADR-0445): the event as the window delivered it, in
//! the input recording's spelling, so both recordings name a key alike.

use flui_platform::EventTime;
use flui_platform::input::keyboard::{
    Code, ImeComposition, Key, KeyEvent, KeyPress, KeyState, Location, NamedKey,
};
use flui_protocol::input_recording as rec;

use super::{DtoError, DtoResult, MODIFIERS, modifiers_to_wire, unread};

pub(super) fn key_to_wire(event: &KeyEvent) -> DtoResult<rec::KeyEvent> {
    Ok(rec::KeyEvent {
        state: match event.state {
            KeyState::Down(KeyPress::First) => rec::KeyState::Down,
            KeyState::Down(KeyPress::AutoRepeat) => rec::KeyState::Repeat,
            KeyState::Down(KeyPress::Unpaired) => rec::KeyState::Unpaired,
            KeyState::Up => rec::KeyState::Up,
        },
        key: match &event.key {
            Key::Character(text) => rec::Key::Character(text.as_str().to_owned()),
            Key::Named(named) => rec::Key::Named(named.as_str().to_owned()),
            Key::Dead(accent) => rec::Key::Dead(*accent),
            _ => return Err(DtoError::Unmirrored("Key")),
        },
        code: event.code.as_str().to_owned(),
        location: match event.location {
            Location::Standard => rec::Location::Standard,
            Location::Left => rec::Location::Left,
            Location::Right => rec::Location::Right,
            Location::Numpad => rec::Location::Numpad,
        },
        modifiers: modifiers_to_wire(event.modifiers)?
            .into_iter()
            .map(|modifier| modifier.name().to_owned())
            .collect::<Vec<String>>(),
        composing: event.composition == ImeComposition::Active,
        t: event.time.as_nanos(),
    })
}

pub(super) fn key_from_wire(event: rec::KeyEvent) -> DtoResult<KeyEvent> {
    let key = match event.key {
        rec::Key::Character(text) => Key::character(text),
        rec::Key::Named(name) => {
            Key::Named(NamedKey::from_w3c(&name).ok_or_else(|| unread(&name))?)
        }
        rec::Key::Dead(accent) => Key::Dead(accent),
    };
    let code = Code::from_w3c(&event.code).ok_or_else(|| unread(&event.code))?;
    let modifiers = event.modifiers.iter().try_fold(
        flui_platform::input::keyboard::Modifiers::NONE,
        |held, name| {
            MODIFIERS
                .iter()
                .find(|(_, spelling)| spelling.name() == name)
                .map(|(modifier, _)| held | *modifier)
                .ok_or_else(|| unread(name))
        },
    )?;
    Ok(KeyEvent::new(
        match event.state {
            rec::KeyState::Down => KeyState::Down(KeyPress::First),
            rec::KeyState::Repeat => KeyState::Down(KeyPress::AutoRepeat),
            rec::KeyState::Unpaired => KeyState::Down(KeyPress::Unpaired),
            rec::KeyState::Up => KeyState::Up,
        },
        key,
        code,
        EventTime::from_nanos(event.t),
    )
    .with_location(match event.location {
        rec::Location::Standard => Location::Standard,
        rec::Location::Left => Location::Left,
        rec::Location::Right => Location::Right,
        rec::Location::Numpad => Location::Numpad,
    })
    .with_modifiers(modifiers)
    .with_composition(if event.composing {
        ImeComposition::Active
    } else {
        ImeComposition::Inactive
    }))
}
