use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
use pg_agent_core::Session;
use pg_config::{AppConfig, ConfigStore};
use pg_geometry::{Point2D, Rect, Size2D};
use pg_i18n::Language;
use pg_model::{DEFAULT_NODE_SIZE, Node};
use pg_shortcuts::MovementKeys;

use crate::file_dock::FileDock;
use crate::runtime_state::RuntimeState;
use crate::settings_view::SettingsPage;
use crate::workspace::{DocumentState, TabId};

pub(crate) const ARROW_MOVE_STEP: f32 = 16.0;
pub(crate) const AGENT_MAX_STEPS: usize = 8;
pub(crate) const AGENT_OUTPUT_LIMIT: usize = 12_000;

pub(crate) struct AppState {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) config: AppConfig,
    pub(crate) config_store: Arc<ConfigStore>,
    pub(crate) movement_keys: MovementKeys,
    pub(crate) documents: Vec<DocumentState>,
    pub(crate) active_tab: usize,
    pub(crate) next_tab_id: TabId,
    pub(crate) agent_prompt: Entity<TextareaState>,
    pub(crate) agent_output: String,
    pub(crate) agent_status: String,
    pub(crate) agent_running: bool,
    pub(crate) agent_session: Session,
    pub(crate) file_dock: Entity<FileDock>,
    pub(crate) settings_open: bool,
    pub(crate) settings_page: SettingsPage,
    pub(crate) settings_model_input: Entity<InputState>,
    pub(crate) runtime: RuntimeState,
    pub(crate) canvas_bounds: Rc<Cell<Option<Rect>>>,
}

pub(crate) fn child_node_position(parent: &Node, child_index: usize) -> Point2D {
    let gap_x = 80.0;
    let step_y = parent.size.height + 24.0;

    Point2D::new(
        parent.position.x + parent.size.width + gap_x,
        parent.position.y + child_index as f32 * step_y,
    )
}

fn text_display_width(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

pub(crate) fn agent_status_text(language: Language, model: &str) -> String {
    let ready = std::env::var("DEEPSEEK_API_KEY")
        .map(|key| !key.trim().is_empty())
        .unwrap_or(false);

    match (language, ready) {
        (Language::ZhCn, true) => format!("DeepSeek · {model} · 已就绪"),
        (Language::ZhCn, false) => format!("DeepSeek · {model} · 未设置 DEEPSEEK_API_KEY"),
        (Language::EnUs, true) => format!("DeepSeek · {model} · ready"),
        (Language::EnUs, false) => format!("DeepSeek · {model} · DEEPSEEK_API_KEY not set"),
    }
}

pub(crate) fn text_node_size(text: &str) -> Size2D {
    let lines: Vec<&str> = text.split('\n').collect();
    let max_width = lines
        .iter()
        .map(|line| text_display_width(line))
        .max()
        .unwrap_or(0);

    let width = (max_width as f32 * 8.0 + 28.0).clamp(DEFAULT_NODE_SIZE.width, 520.0);
    let height = (lines.len() as f32 * 22.0 + 16.0).clamp(DEFAULT_NODE_SIZE.height, 280.0);

    Size2D::new(width, height)
}
