use super::MouseBtn;

// Terminaste reports whether mouse input is enabled, but combines the three tracking modes.
#[derive(Default, Clone, Copy)]
enum Motion {
    #[default]
    Clicks,
    Drag,
    Hover,
}

#[derive(Default, Clone, Copy)]
enum Sequence {
    #[default]
    Text,
    Escape,
    Csi,
    Private(Motion, u16),
}

#[derive(Default)]
pub(super) struct Tracking {
    sequence: Sequence,
    mode: Motion,
}

impl Tracking {
    pub(super) fn motion(&self, button: MouseBtn) -> bool {
        match self.mode {
            Motion::Clicks => false,
            Motion::Drag => !matches!(button, MouseBtn::None),
            Motion::Hover => true,
        }
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) {
        use Sequence::*;
        let mut rest = bytes;
        while !rest.is_empty() {
            if matches!(self.sequence, Text) {
                let Some(start) = rest.iter().position(|b| *b == 27) else { break };
                rest = &rest[start..];
            }
            self.step(rest[0]);
            rest = &rest[1..];
        }
    }

    fn step(&mut self, byte: u8) {
        use Sequence::*;
        self.sequence = match (self.sequence, byte) {
            (_, 27) => Escape,
            (Escape, b'[') => Csi,
            (Csi, b'?') => Private(self.mode, 0),
            (Private(mode, value), b'0'..=b'9') => {
                Private(mode, value.saturating_mul(10).saturating_add(u16::from(byte - b'0')))
            }
            (Private(previous, value), b';' | b'h') => {
                let mode = match value {
                    1000 => Motion::Clicks,
                    1002 => Motion::Drag,
                    1003 => Motion::Hover,
                    _ => previous,
                };
                if byte == b';' {
                    Private(mode, 0)
                } else {
                    self.mode = mode;
                    Text
                }
            }
            _ => Text,
        };
    }
}
