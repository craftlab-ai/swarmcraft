//! Official SwarmCraft Dark Minimal theme palette (120fps GPUI-ready RGBA tokens).

use serde::{Deserialize, Serialize};
use swarm_engine::{AgentKind, AgentState, QuotaStatus};

/// Normalized RGBA color (0..=255) easily convertible to `gpui::Rgba` or CSS hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub fn to_hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!(
                "#{:02X}{:02X}{:02X}{:02X}",
                self.r, self.g, self.b, self.a
            )
        }
    }
}

/// SwarmCraft Dark Minimal palette matching the approved v2 design system.
#[derive(Debug, Clone, Copy)]
pub struct SwarmTheme {
    pub canvas_bg: Color,
    pub dot_grid: Color,
    pub surface_card: Color,
    pub surface_panel: Color,
    pub border_subtle: Color,
    pub border_selected: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub accent_blue: Color,
    pub accent_cyan: Color,
    pub accent_purple: Color,
    pub status_working: Color,
    pub status_waiting: Color,
    pub status_stopped: Color,
    pub status_killed: Color,
    pub warning_amber: Color,
    pub channel_fill: Color,
    pub channel_border: Color,
}

impl Default for SwarmTheme {
    fn default() -> Self {
        Self {
            canvas_bg: Color::rgb(10, 10, 12),          // #0A0A0C
            dot_grid: Color::rgba(255, 255, 255, 18),   // subtle dot grid
            surface_card: Color::rgb(19, 20, 24),       // #131418
            surface_panel: Color::rgb(15, 16, 20),      // #0F1014
            border_subtle: Color::rgb(38, 41, 50),      // #262932
            border_selected: Color::rgb(59, 130, 246),  // #3B82F6 electric blue
            text_primary: Color::rgb(241, 245, 249),    // #F1F5F9
            text_secondary: Color::rgb(148, 163, 184),  // #94A3B8
            text_muted: Color::rgb(100, 116, 139),      // #64748B
            accent_blue: Color::rgb(59, 130, 246),      // #3B82F6
            accent_cyan: Color::rgb(34, 211, 238),      // #22D3EE (@mention beam)
            accent_purple: Color::rgb(168, 85, 247),    // #A855F7 (governance)
            status_working: Color::rgb(34, 197, 94),    // #22C55E
            status_waiting: Color::rgb(245, 158, 11),   // #F59E0B
            status_stopped: Color::rgb(100, 116, 139),  // #64748B
            status_killed: Color::rgb(239, 68, 68),     // #EF4444
            warning_amber: Color::rgb(251, 191, 36),    // #FBBF24 (429 fallback)
            channel_fill: Color::rgba(30, 41, 59, 64),
            channel_border: Color::rgba(56, 189, 248, 90),
        }
    }
}

impl SwarmTheme {
    pub fn state_color(&self, state: AgentState) -> Color {
        match state {
            AgentState::Working => self.status_working,
            AgentState::Waiting => self.status_waiting,
            AgentState::Stopped => self.status_stopped,
            AgentState::Killed => self.status_killed,
        }
    }

    pub fn role_accent(&self, kind: AgentKind) -> Color {
        match kind {
            AgentKind::Coordinator => self.accent_blue,
            AgentKind::Worker => self.accent_cyan,
            AgentKind::Verifier => self.status_working,
            AgentKind::Helper => self.text_secondary,
            AgentKind::Narrator | AgentKind::Monitor => self.accent_purple,
        }
    }

    pub fn quota_color(&self, quota: QuotaStatus) -> Color {
        match quota {
            QuotaStatus::Ok => self.status_working,
            QuotaStatus::Low => self.warning_amber,
            QuotaStatus::Exhausted => self.status_killed,
        }
    }
}
