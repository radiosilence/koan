//! What every route is asked with. Who may ask is said by the folder that a
//! route is in: what is in `_signed-in/` is behind the gate, and in its
//! `_shell/_admin/` an admin's alone, while what is in `_outside/` is how to
//! get past the gate.

pub type Context = crate::ui::UiState;
