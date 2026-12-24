//! What the keyboard sends to a page.

use aegis_page::{Key, KeyPress};
use eframe::egui::{self, Event, ImeEvent};

use crate::page::Command;

/// What a page has to do for the things that happened to the keyboard.
pub fn commands_for(events: &[Event]) -> Vec<Command> {
    events.iter().filter_map(command_for).collect()
}

fn command_for(event: &Event) -> Option<Command> {
    Some(match event {
        // This one is a key too, because it is not only for texts.
        Event::Text(text) if text == " " => return None,
        Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) => Command::Type(text.clone()),
        Event::Paste(text) => Command::Paste(text.clone()),
        Event::Copy => Command::Copy { cut: false },
        Event::Cut => Command::Copy { cut: true },
        Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } => Command::Press(vec![KeyPress {
            key: key_for(*key, modifiers.ctrl && !modifiers.alt)?,
            shift: modifiers.shift,
            control: modifiers.ctrl,
            alt: modifiers.alt,
            is_repeated: *repeat,
        }]),
        _ => return None,
    })
}

/// Other keys come as texts.
fn key_for(key: egui::Key, has_letters: bool) -> Option<Key> {
    Some(match key {
        egui::Key::Enter => Key::Enter,
        egui::Key::Tab => Key::Tab,
        egui::Key::Space => Key::Space,
        egui::Key::Backspace => Key::Backspace,
        egui::Key::Delete => Key::Delete,
        egui::Key::Escape => Key::Escape,
        egui::Key::ArrowLeft => Key::Left,
        egui::Key::ArrowRight => Key::Right,
        egui::Key::ArrowUp => Key::Up,
        egui::Key::ArrowDown => Key::Down,
        egui::Key::Home => Key::Home,
        egui::Key::End => Key::End,
        egui::Key::PageUp => Key::PageUp,
        egui::Key::PageDown => Key::PageDown,
        key if has_letters => {
            let mut name = key.name().chars();
            let letter = name.next().filter(char::is_ascii_alphabetic)?;
            if name.next().is_some() {
                return None;
            }
            Key::Letter(letter.to_ascii_lowercase())
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use eframe::egui::Modifiers;

    use super::*;

    fn event(key: egui::Key, modifiers: Modifiers, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn keys_and_texts_come_once() {
        let commands = commands_for(&[
            event(egui::Key::A, Modifiers::NONE, true),
            Event::Text("a".into()),
            event(egui::Key::A, Modifiers::NONE, false),
            event(egui::Key::Space, Modifiers::NONE, true),
            Event::Text(" ".into()),
            event(egui::Key::A, Modifiers::CTRL, true),
            event(egui::Key::F1, Modifiers::CTRL, true),
            Event::Cut,
        ]);
        let all = KeyPress {
            control: true,
            ..KeyPress::new(Key::Letter('a'))
        };
        assert_eq!(
            commands,
            [
                Command::Type("a".into()),
                Command::Press(vec![KeyPress::new(Key::Space)]),
                Command::Press(vec![all]),
                Command::Copy { cut: true },
            ]
        );
    }
}
