use objc2_app_kit::{NSEvent, NSEventModifierFlags};

fn special_key(c: char) -> Option<&'static str> {
    Some(match c as u32 {
        0xF700 => "UP",
        0xF701 => "DOWN",
        0xF702 => "LEFT",
        0xF703 => "RIGHT",
        0xF704 => "F1",
        0xF705 => "F2",
        0xF706 => "F3",
        0xF707 => "F4",
        0xF708 => "F5",
        0xF709 => "F6",
        0xF70A => "F7",
        0xF70B => "F8",
        0xF70C => "F9",
        0xF70D => "F10",
        0xF70E => "F11",
        0xF70F => "F12",
        0xF727 => "INS",
        0xF728 => "DEL",
        0xF729 => "HOME",
        0xF72B => "END",
        0xF72C => "PGUP",
        0xF72D => "PGDWN",
        0x7F | 0x08 => "BS",
        0x0D => "ENTER",
        0x03 => "KP_ENTER",
        0x1B => "ESC",
        0x09 | 0x19 => "TAB",
        0x20 => "SPACE",
        0x23 => "SHARP",
        _ => return None,
    })
}

pub fn mpv_key_name(event: &NSEvent) -> Option<String> {
    let chars = event.charactersIgnoringModifiers()?.to_string();
    let c = chars.chars().next()?;
    let flags = event.modifierFlags();
    let mut name = String::new();
    let special = special_key(c);
    if special.is_some() && flags.contains(NSEventModifierFlags::Shift) {
        name.push_str("Shift+");
    }
    if flags.contains(NSEventModifierFlags::Control) {
        name.push_str("Ctrl+");
    }
    if flags.contains(NSEventModifierFlags::Option) {
        name.push_str("Alt+");
    }
    if flags.contains(NSEventModifierFlags::Command) {
        name.push_str("Meta+");
    }
    match special {
        Some(s) => name.push_str(s),
        None if c.is_control() => return None,
        None => name.push(c),
    }
    Some(name)
}
