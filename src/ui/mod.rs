//! Desktop UI workspace composed of isolated GPUI entities and pure modules.
mod shell;

use gpui_kit::{Context, Window};

/// Root desktop view for Pixiview.
pub struct WorkspaceView;

impl WorkspaceView {
    #[must_use]
    pub const fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self
    }
}
