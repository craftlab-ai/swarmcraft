//! `swarm_ui`: Agent-First Shell, deterministic hierarchical Organogram Canvas (GPUI-ready),
//! Message Board Panel, Agent Inspector Drawer, and Time-Travel Replay UI for SwarmCraft IDE.

pub mod board_panel;
pub mod inspector_drawer;
pub mod layout_engine;
pub mod organogram_view;
pub mod shell_view;
pub mod theme;

pub use board_panel::{BoardFeedItem, BoardPanelTab, MessageBoardPanelState};
pub use inspector_drawer::{AgentInspectorState, InspectorSnapshot, McpToggleItem};
pub use layout_engine::{
    BezierEdge, ChannelGroupBox, EdgeKind, LayoutEngine, OrganogramLayout, Point, PositionedNode,
    Rect,
};
pub use organogram_view::{
    NodeCardModel, OrganogramScene, OrganogramViewState, TimeTravelMode, TimeTravelScrubber,
    ViewportTransform,
};
pub use shell_view::{
    AgentFirstView, HeroScreenState, SwarmShellState, TitleBarSummary, WorkbenchMode,
};
pub use theme::{Color, SwarmTheme};
