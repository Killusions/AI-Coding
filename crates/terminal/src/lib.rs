//! Native Terminaste core and off-main-thread PTY session worker.

// Unsafe FFI is confined to `ffi_fns`, `ghostty`, and the single native `polling::Poller::add`
// call in `inbox`; every other module (and the entire `wasm32` host build) forbids unsafe code.
#![cfg_attr(target_arch = "wasm32", forbid(unsafe_code))]
#![cfg_attr(not(target_arch = "wasm32"), deny(unsafe_code))]
#![deny(clippy::undocumented_unsafe_blocks)]

mod compress;
mod connection;
#[cfg(not(target_arch = "wasm32"))]
#[path = "terminaste.rs"]
pub mod core;
pub mod ffi;
mod grapheme;
mod inbox;
pub mod persistent_pty;
mod publish;
pub mod pty;
mod pty_worker;
pub mod theme;
pub mod types;
#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(not(target_arch = "wasm32"))]
pub use core::VtCore;
#[cfg(target_arch = "wasm32")]
pub use wasm::WasmVtCore as VtCore;
pub use ffi::GhosttyKey;
pub use grapheme::Grapheme;
pub use types::CommandMark;
pub use pty::{
    DEFAULT_SCROLLBACK_LINES, MAX_PERSIST_SCROLLBACK, PersistedTerminal, RestoreState,
    SessionPersistHandle, SessionStatus, StreamHandle, TerminalConfig, TerminalSession,
};
pub use theme::{Rgb, TerminalTheme};
pub use types::{
    BgSpan, CellFlags, CursorShape, CursorSnapshot, FindHit, FindView, GridPoint, HyperlinkSpan, HyperlinkView, KeyAction, KeyInput, MouseBtn,
    MouseInput, MouseKind, RenderedCell, ScrollOp, ScrollbarSnapshot, SelectionOp, TerminalRow,
    TerminalSnapshot, UnderlineKind, VtEvent,
};
