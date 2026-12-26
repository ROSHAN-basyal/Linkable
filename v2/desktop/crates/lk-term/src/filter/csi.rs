//! The parts of one CSI sequence.

use std::borrow::Cow;

pub(super) struct Csi<'a> {
    pub(super) prefix: Option<u8>,
    parameters: Cow<'a, [u8]>,
    intermediates: Cow<'a, [u8]>,
    last: u8,
}

impl<'a> Csi<'a> {
    /// `body` is everything after `ESC [`.
    pub(super) fn parse(body: &'a [u8]) -> Option<Self> {
        let (&last, fields) = body.split_last()?;
        let is_control = |byte: &u8| *byte < 0x20 || *byte == 0x7f;
        let fields: Cow<'a, [u8]> = if fields.iter().any(is_control) {
            fields.iter().copied().filter(|byte| !is_control(byte)).collect::<Vec<_>>().into()
        } else {
            fields.into()
        };
        let prefix = fields.first().copied().filter(|byte| matches!(byte, b'<'..=b'?'));
        let start = usize::from(prefix.is_some());
        let split = fields.iter().position(|byte| matches!(byte, 0x20..=0x2f)).unwrap_or(fields.len()).max(start);
        let (parameters, intermediates) = match fields {
            Cow::Borrowed(fields) => (fields[start..split].into(), fields[split..].into()),
            Cow::Owned(fields) => (fields[start..split].to_vec().into(), fields[split..].to_vec().into()),
        };
        Some(Self { prefix, parameters, intermediates, last })
    }

    /// What decides the meaning: prefix, intermediate bytes, final byte.
    pub(super) fn command(&self) -> (Option<u8>, &[u8], u8) {
        (self.prefix, &self.intermediates, self.last)
    }

    /// Missing numbers count as 0. `None` when there is anything but plain numbers.
    pub(super) fn numbers(&self) -> Option<Vec<u16>> {
        if self.parameters.is_empty() {
            return Some(Vec::new());
        }
        self.parameters
            .split(|&byte| byte == b';')
            .map(|field| if field.is_empty() { Some(0) } else { decimal(field) })
            .collect()
    }
}

pub(super) fn decimal(bytes: &[u8]) -> Option<u16> {
    if bytes.iter().all(u8::is_ascii_digit) { std::str::from_utf8(bytes).ok()?.parse().ok() } else { None }
}
