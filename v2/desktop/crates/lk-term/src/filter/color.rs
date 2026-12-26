pub(crate) const FOREGROUND: u16 = 256;
pub(crate) const BACKGROUND: u16 = 257;
pub(crate) const CURSOR: u16 = 258;

type Rgb = (u16, u16, u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ColorReply {
    pub(crate) index: u16,
    pub(crate) rgb: Rgb,
}

/// What the local viewer found out about the PC terminal. It stays when that window is closed.
pub(crate) struct Colors {
    terminal: [Option<Rgb>; CURSOR as usize + 1],
    /// The PC terminal understands the kitty keyboard protocol.
    pub(crate) kitty_keyboard: bool,
}

impl Default for Colors {
    fn default() -> Self {
        Self { terminal: [None; CURSOR as usize + 1], kitty_keyboard: false }
    }
}

impl Colors {
    /// Asks the PC terminal for its default colours and the 16 that users can change. One question
    /// per OSC, because some terminals only look at the first.
    pub(crate) fn probe() -> Vec<u8> {
        let mut probe = b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b]12;?\x1b\\".to_vec();
        for index in 0..16 {
            probe.extend_from_slice(format!("\x1b]4;{index};?\x1b\\").as_bytes());
        }
        probe
    }

    /// Whether the background is dark. `None` until the PC terminal has told its colour.
    pub(crate) fn dark(&self) -> Option<bool> {
        let (r, g, b) = self.terminal[usize::from(BACKGROUND)]?;
        // Perceived brightness (Rec. 601), of at most 1000 * 65535.
        let brightness = 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b);
        Some(brightness < 500 * u32::from(u16::MAX))
    }

    pub(crate) fn set(&mut self, reply: ColorReply) {
        if let Some(color) = self.terminal.get_mut(usize::from(reply.index)) {
            *color = Some(reply.rgb);
        }
    }

    pub(super) fn get(&self, index: u16) -> Option<Rgb> {
        self.terminal.get(usize::from(index)).copied().flatten().or_else(|| match index {
            0..=255 => Some(xterm_palette(index)),
            FOREGROUND => Some(expand((229, 229, 229))),
            BACKGROUND => Some((0, 0, 0)),
            CURSOR => self.get(FOREGROUND),
            _ => None,
        })
    }
}

pub(super) fn expand((r, g, b): (u8, u8, u8)) -> Rgb {
    (u16::from(r) * 257, u16::from(g) * 257, u16::from(b) * 257)
}

fn xterm_palette(index: u16) -> Rgb {
    const ANSI: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    const LEVEL: [u8; 6] = [0, 95, 135, 175, 215, 255];
    if let Some(&rgb) = ANSI.get(usize::from(index)) {
        expand(rgb)
    } else if index < 232 {
        let cube = usize::from(index - 16);
        expand((LEVEL[cube / 36], LEVEL[cube / 6 % 6], LEVEL[cube % 6]))
    } else {
        let gray = 8 + (index as u8 - 232) * 10;
        expand((gray, gray, gray))
    }
}

pub(super) fn parse_rgb(value: &[u8]) -> Option<Rgb> {
    if let Some(fields) = value.strip_prefix(b"rgb:") {
        let mut fields = fields.split(|&byte| byte == b'/');
        let red = component(fields.next()?)?;
        let green = component(fields.next()?)?;
        let blue = component(fields.next()?)?;
        return fields.next().is_none().then_some((red, green, blue));
    }
    let fields = value.strip_prefix(b"#")?;
    let width = fields.len() / 3;
    if fields.len() != width * 3 || !(1..=4).contains(&width) {
        return None;
    }
    Some((component(&fields[..width])?, component(&fields[width..2 * width])?, component(&fields[2 * width..])?))
}

fn component(field: &[u8]) -> Option<u16> {
    if !(1..=4).contains(&field.len()) {
        return None;
    }
    let component = u32::from(u16::from_str_radix(std::str::from_utf8(field).ok()?, 16).ok()?);
    let maximum = (1_u32 << (4 * field.len())) - 1;
    Some((component * u32::from(u16::MAX) / maximum) as u16)
}
