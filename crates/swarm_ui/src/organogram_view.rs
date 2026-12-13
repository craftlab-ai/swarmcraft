//! Interactive Organogram Canvas state, Viewport pan/zoom, NodeCard view-models,
//! Time-Travel Replay scrubber, and GPUI-ready scene/SVG emitter.

use crate::layout_engine::{
    BezierEdge, ChannelGroupBox, EdgeKind, LayoutEngine, OrganogramLayout, Point, Rect,
};
use crate::theme::{Color, SwarmTheme};
use serde::{Deserialize, Serialize};
use swarm_engine::{
    AgentKind, AgentNode, AgentState, BoardMessage, QuotaStatus, SwarmSnapshot, WorkspaceMode,
};

/// Time-Travel scrubber state over SQLite `#seq` events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeTravelMode {
    Live,
    Replay { seq: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeTravelScrubber {
    pub mode: TimeTravelMode,
    pub max_seq: u64,
}

impl Default for TimeTravelScrubber {
    fn default() -> Self {
        Self {
            mode: TimeTravelMode::Live,
            max_seq: 0,
        }
    }
}

impl TimeTravelScrubber {
    pub fn update_head(&mut self, max_seq: u64) {
        self.max_seq = max_seq;
    }

    pub fn scrub_to(&mut self, seq: u64) {
        let clamped = seq.min(self.max_seq);
        if clamped == self.max_seq && self.max_seq > 0 {
            self.mode = TimeTravelMode::Live;
        } else {
            self.mode = TimeTravelMode::Replay { seq: clamped };
        }
    }

    pub fn step_back(&mut self) {
        let current = self.active_seq();
        self.mode = TimeTravelMode::Replay {
            seq: current.saturating_sub(1),
        };
    }

    pub fn step_forward(&mut self) {
        let next = (self.active_seq() + 1).min(self.max_seq);
        if next >= self.max_seq {
            self.mode = TimeTravelMode::Live;
        } else {
            self.mode = TimeTravelMode::Replay { seq: next };
        }
    }

    pub fn return_to_live(&mut self) {
        self.mode = TimeTravelMode::Live;
    }

    pub fn active_seq(&self) -> u64 {
        match self.mode {
            TimeTravelMode::Live => self.max_seq,
            TimeTravelMode::Replay { seq } => seq.min(self.max_seq),
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self.mode, TimeTravelMode::Live)
    }
}

/// 2D camera transform for 120fps GPUI canvas pan & zoom.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ViewportTransform {
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
}

impl Default for ViewportTransform {
    fn default() -> Self {
        Self {
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
        }
    }
}

impl ViewportTransform {
    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan_x += dx;
        self.pan_y += dy;
    }

    pub fn zoom_by(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(0.25, 2.5);
    }

    pub fn reset(&mut self) {
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.zoom = 1.0;
    }

    pub fn screen_to_world(&self, screen: Point) -> Point {
        Point {
            x: (screen.x - self.pan_x) / self.zoom,
            y: (screen.y - self.pan_y) / self.zoom,
        }
    }

    pub fn fit_content(&mut self, content: Rect, viewport_w: f32, viewport_h: f32) {
        if content.width <= 0.0 || content.height <= 0.0 {
            return;
        }
        let scale_x = viewport_w / content.width;
        let scale_y = viewport_h / content.height;
        self.zoom = scale_x.min(scale_y).clamp(0.35, 1.25);
        self.pan_x = (viewport_w - content.width * self.zoom) * 0.5 - content.x * self.zoom;
        self.pan_y = (viewport_h - content.height * self.zoom) * 0.5 - content.y * self.zoom;
    }
}

/// Fully resolved view-model for a single node card in the GPUI organogram.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeCardModel {
    pub name: String,
    pub kind: AgentKind,
    pub state: AgentState,
    pub status_color: Color,
    pub accent_color: Color,
    pub model: String,
    pub finops_label: String,
    pub worktree_pill: Option<String>,
    pub allowed_mcps: Vec<String>,
    pub quota_alert: Option<String>,
    pub activity_line: String,
    pub bounds: Rect,
    pub selected: bool,
}

impl NodeCardModel {
    pub fn from_agent(
        agent: &AgentNode,
        bounds: Rect,
        selected: bool,
        theme: &SwarmTheme,
    ) -> Self {
        let total_tokens = agent.input_tokens + agent.output_tokens;
        let tok_str = if total_tokens >= 1_000 {
            format!("{:.1}k tok", total_tokens as f64 / 1_000.0)
        } else {
            format!("{} tok", total_tokens)
        };
        let finops_label = format!("${:.3} · {}", agent.cost_usd, tok_str);

        let worktree_pill = match agent.workspace_mode {
            WorkspaceMode::Inherit => None,
            WorkspaceMode::Share => Some(format!(
                "share: {}",
                agent.branch_name.as_deref().unwrap_or("worktree")
            )),
            WorkspaceMode::Branch => Some(format!(
                "branch: {}",
                agent.branch_name.as_deref().unwrap_or("clone")
            )),
        };

        let quota_alert = match agent.quota_status {
            QuotaStatus::Ok => None,
            QuotaStatus::Low => Some("Low Quota".into()),
            QuotaStatus::Exhausted => Some("429 Auto-Fallback".into()),
        };

        let activity_line = agent
            .current_activity
            .clone()
            .unwrap_or_else(|| format!("{:?}", agent.state).to_lowercase());

        Self {
            name: agent.name.clone(),
            kind: agent.kind,
            state: agent.state,
            status_color: theme.state_color(agent.state),
            accent_color: theme.role_accent(agent.kind),
            model: agent.model.clone(),
            finops_label,
            worktree_pill,
            allowed_mcps: agent.allowed_mcps.clone(),
            quota_alert,
            activity_line,
            bounds,
            selected,
        }
    }
}

/// Complete render frame consumed by `gpui::canvas()` or exported to SVG.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganogramScene {
    pub cards: Vec<NodeCardModel>,
    pub channel_boxes: Vec<ChannelGroupBox>,
    pub edges: Vec<BezierEdge>,
    pub content_bounds: Rect,
    pub active_seq: u64,
    pub is_live: bool,
}

/// Stateful controller for the Organogram Canvas.
#[derive(Debug, Clone)]
pub struct OrganogramViewState {
    pub theme: SwarmTheme,
    pub viewport: ViewportTransform,
    pub selected_agent: Option<String>,
    pub channel_filter: Option<String>,
    pub scrubber: TimeTravelScrubber,
    last_layout: Option<OrganogramLayout>,
}

impl Default for OrganogramViewState {
    fn default() -> Self {
        Self {
            theme: SwarmTheme::default(),
            viewport: ViewportTransform::default(),
            selected_agent: None,
            channel_filter: None,
            scrubber: TimeTravelScrubber::default(),
            last_layout: None,
        }
    }
}

impl OrganogramViewState {
    pub fn build_scene(
        &mut self,
        snapshot: &SwarmSnapshot,
        recent_messages: &[BoardMessage],
    ) -> OrganogramScene {
        let layout =
            LayoutEngine::compute(snapshot, self.channel_filter.as_deref(), recent_messages);

        let mut cards = Vec::with_capacity(layout.nodes.len());
        for (name, positioned) in &layout.nodes {
            if let Some(agent) = snapshot.agents.iter().find(|a| &a.name == name) {
                let selected = self.selected_agent.as_deref() == Some(name.as_str());
                cards.push(NodeCardModel::from_agent(
                    agent,
                    positioned.bounds,
                    selected,
                    &self.theme,
                ));
            }
        }
        cards.sort_by(|a, b| a.name.cmp(&b.name));

        let scene = OrganogramScene {
            cards,
            channel_boxes: layout.channel_boxes.clone(),
            edges: layout.edges.clone(),
            content_bounds: layout.content_bounds,
            active_seq: self.scrubber.active_seq(),
            is_live: self.scrubber.is_live(),
        };
        self.last_layout = Some(layout);
        scene
    }

    /// Hit-tests a screen coordinate against rendered node cards and selects the hit node.
    pub fn click_at(&mut self, screen_point: Point) -> Option<String> {
        let world = self.viewport.screen_to_world(screen_point);
        let hit = self.last_layout.as_ref().and_then(|layout| {
            layout
                .nodes
                .values()
                .find(|n| n.bounds.contains(world))
                .map(|n| n.name.clone())
        });
        self.selected_agent = hit.clone();
        hit
    }

    /// Exports an `OrganogramScene` to standalone dark-theme SVG for instant visual debugging.
    pub fn scene_to_svg(&self, scene: &OrganogramScene) -> String {
        let b = scene.content_bounds;
        let w = b.width.max(800.0);
        let h = b.height.max(500.0);
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}\" height=\"{}\" style=\"background:{}\">\n",
            b.x,
            b.y,
            w,
            h,
            w,
            h,
            self.theme.canvas_bg.to_hex()
        );

        for ch in &scene.channel_boxes {
            svg.push_str(&format!(
                "  <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"12\" fill=\"#1E293B\" fill-opacity=\"0.28\" stroke=\"#38BDF8\" stroke-opacity=\"0.45\"/>\n",
                ch.bounds.x, ch.bounds.y, ch.bounds.width, ch.bounds.height
            ));
            svg.push_str(&format!(
                "  <text x=\"{}\" y=\"{}\" fill=\"#38BDF8\" font-family=\"monospace\" font-size=\"13\">#{}</text>\n",
                ch.bounds.x + 12.0,
                ch.bounds.y + 22.0,
                ch.channel
            ));
        }

        for edge in &scene.edges {
            let (stroke, dash) = match edge.kind {
                EdgeKind::Hierarchy => ("#475569", ""),
                EdgeKind::Mention => ("#22D3EE", " stroke-dasharray=\"6 4\""),
            };
            svg.push_str(&format!(
                "  <path d=\"M {} {} C {} {}, {} {}, {} {}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\"{}/>\n",
                edge.p0.x, edge.p0.y, edge.p1.x, edge.p1.y, edge.p2.x, edge.p2.y, edge.p3.x, edge.p3.y, stroke, dash
            ));
        }

        for card in &scene.cards {
            let border = if card.selected {
                self.theme.border_selected.to_hex()
            } else {
                self.theme.border_subtle.to_hex()
            };
            svg.push_str(&format!(
                "  <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"10\" fill=\"{}\" stroke=\"{}\" stroke-width=\"{}\"/>\n",
                card.bounds.x,
                card.bounds.y,
                card.bounds.width,
                card.bounds.height,
                self.theme.surface_card.to_hex(),
                border,
                if card.selected { 2 } else { 1 }
            ));
            svg.push_str(&format!(
                "  <circle cx=\"{}\" cy=\"{}\" r=\"5\" fill=\"{}\"/>\n",
                card.bounds.x + 16.0,
                card.bounds.y + 22.0,
                card.status_color.to_hex()
            ));
            svg.push_str(&format!(
                "  <text x=\"{}\" y=\"{}\" fill=\"#F1F5F9\" font-family=\"monospace\" font-size=\"14\" font-weight=\"bold\">@{}</text>\n",
                card.bounds.x + 28.0,
                card.bounds.y + 26.0,
                card.name
            ));
            svg.push_str(&format!(
                "  <text x=\"{}\" y=\"{}\" fill=\"#94A3B8\" font-family=\"monospace\" font-size=\"11\">{} | {}</text>\n",
                card.bounds.x + 14.0,
                card.bounds.y + 50.0,
                card.model,
                card.finops_label
            ));
        }

        svg.push_str("</svg>\n");
        svg
    }
}
