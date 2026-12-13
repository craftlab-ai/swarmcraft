//! Deterministic hierarchical (Sugiyama-style) organogram layout engine.
//!
//! Positions:
//! - Level 0: `@coordinator` centered at top, flanked by governance nodes (`@narrator` left, `@monitor` right).
//! - Level 1: Channel container boxes (`#parser`, `#ui`, ...) wrapping their subscribed members.
//! - Level 2: `Workers` and `Verifiers`.
//! - Level 3: `Helpers` directly underneath their parent worker.
//!
//! Also computes cubic Bézier curves for solid hierarchy edges and animated dashed cyan `@mention` beams.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use swarm_engine::{AgentKind, AgentNode, BoardMessage, SwarmSnapshot};

pub const CARD_WIDTH: f32 = 240.0;
pub const CARD_HEIGHT: f32 = 128.0;
pub const H_GAP: f32 = 44.0;
pub const V_GAP: f32 = 88.0;
pub const CHANNEL_PAD_X: f32 = 22.0;
pub const CHANNEL_PAD_TOP: f32 = 38.0;
pub const CHANNEL_PAD_BOTTOM: f32 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn center(&self) -> Point {
        Point {
            x: self.x + self.width * 0.5,
            y: self.y + self.height * 0.5,
        }
    }

    pub fn top_center(&self) -> Point {
        Point {
            x: self.x + self.width * 0.5,
            y: self.y,
        }
    }

    pub fn bottom_center(&self) -> Point {
        Point {
            x: self.x + self.width * 0.5,
            y: self.y + self.height,
        }
    }

    pub fn left_center(&self) -> Point {
        Point {
            x: self.x,
            y: self.y + self.height * 0.5,
        }
    }

    pub fn right_center(&self) -> Point {
        Point {
            x: self.x + self.width,
            y: self.y + self.height * 0.5,
        }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.x + self.width && p.y >= self.y && p.y <= self.y + self.height
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PositionedNode {
    pub name: String,
    pub kind: AgentKind,
    pub level: u8,
    pub primary_channel: String,
    pub bounds: Rect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelGroupBox {
    pub channel: String,
    pub topic: String,
    pub bounds: Rect,
    pub member_names: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    /// Solid structural edge (`parent -> child`).
    Hierarchy,
    /// Dashed animated cyan beam triggered by a recent `@mention` on the board.
    Mention,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BezierEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    pub label: Option<String>,
    pub seq: Option<u64>,
    pub p0: Point,
    pub p1: Point,
    pub p2: Point,
    pub p3: Point,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganogramLayout {
    pub nodes: HashMap<String, PositionedNode>,
    pub channel_boxes: Vec<ChannelGroupBox>,
    pub edges: Vec<BezierEdge>,
    pub content_bounds: Rect,
}

/// Computes a deterministic hierarchical layout from a `SwarmSnapshot` and optional channel filter.
pub struct LayoutEngine;

impl LayoutEngine {
    pub fn compute(
        snapshot: &SwarmSnapshot,
        channel_filter: Option<&str>,
        recent_messages: &[BoardMessage],
    ) -> OrganogramLayout {
        let mut nodes: HashMap<String, PositionedNode> = HashMap::new();

        // Filter visible agents (Coordinator, Narrator, Monitor are always visible).
        let visible_agents: Vec<&AgentNode> = snapshot
            .agents
            .iter()
            .filter(|a| match channel_filter {
                None | Some("main") => true,
                Some(ch) => {
                    matches!(
                        a.kind,
                        AgentKind::Coordinator | AgentKind::Narrator | AgentKind::Monitor
                    ) || a.channels.iter().any(|c| c == ch)
                }
            })
            .collect();

        // Partition by hierarchy role
        let mut workers_and_verifiers: Vec<&AgentNode> = visible_agents
            .iter()
            .copied()
            .filter(|a| matches!(a.kind, AgentKind::Worker | AgentKind::Verifier))
            .collect();
        workers_and_verifiers.sort_by(|a, b| {
            primary_channel(a)
                .cmp(primary_channel(b))
                .then_with(|| a.name.cmp(&b.name))
        });

        let mut helpers_by_parent: BTreeMap<String, Vec<&AgentNode>> = BTreeMap::new();
        for a in visible_agents
            .iter()
            .copied()
            .filter(|a| a.kind == AgentKind::Helper)
        {
            let parent = a
                .parent
                .clone()
                .unwrap_or_else(|| "coordinator".to_string());
            helpers_by_parent.entry(parent).or_default().push(a);
        }
        for list in helpers_by_parent.values_mut() {
            list.sort_by(|a, b| a.name.cmp(&b.name));
        }

        // Group Level 2 nodes by primary channel
        let mut channel_groups: BTreeMap<String, Vec<&AgentNode>> = BTreeMap::new();
        for a in &workers_and_verifiers {
            channel_groups
                .entry(primary_channel(a).to_string())
                .or_default()
                .push(*a);
        }

        // Compute Level 2 horizontal placement
        let level2_y = 48.0 + CARD_HEIGHT + V_GAP + CHANNEL_PAD_TOP;
        let level3_y = level2_y + CARD_HEIGHT + V_GAP;

        let mut cursor_x = 80.0f32;
        let mut channel_boxes = Vec::new();
        let topic_map: HashMap<&str, &str> = snapshot
            .channels
            .iter()
            .map(|c| (c.name.as_str(), c.topic.as_str()))
            .collect();

        for (ch_name, members) in &channel_groups {
            let group_start_x = cursor_x;
            let mut member_names = Vec::new();
            let mut max_bottom = level2_y + CARD_HEIGHT;

            for agent in members {
                let helper_count = helpers_by_parent
                    .get(&agent.name)
                    .map(|v| v.len())
                    .unwrap_or(0);
                let span_slots = helper_count.max(1) as f32;
                let span_width = span_slots * CARD_WIDTH + (span_slots - 1.0) * H_GAP;

                let card_x = cursor_x + (span_width - CARD_WIDTH) * 0.5;
                nodes.insert(
                    agent.name.clone(),
                    PositionedNode {
                        name: agent.name.clone(),
                        kind: agent.kind,
                        level: 2,
                        primary_channel: ch_name.clone(),
                        bounds: Rect {
                            x: card_x,
                            y: level2_y,
                            width: CARD_WIDTH,
                            height: CARD_HEIGHT,
                        },
                    },
                );
                member_names.push(agent.name.clone());

                // Position Level 3 helpers centered beneath their parent worker
                if let Some(helpers) = helpers_by_parent.get(&agent.name) {
                    let mut hx = cursor_x;
                    for helper in helpers {
                        nodes.insert(
                            helper.name.clone(),
                            PositionedNode {
                                name: helper.name.clone(),
                                kind: helper.kind,
                                level: 3,
                                primary_channel: ch_name.clone(),
                                bounds: Rect {
                                    x: hx,
                                    y: level3_y,
                                    width: CARD_WIDTH,
                                    height: CARD_HEIGHT,
                                },
                            },
                        );
                        member_names.push(helper.name.clone());
                        max_bottom = max_bottom.max(level3_y + CARD_HEIGHT);
                        hx += CARD_WIDTH + H_GAP;
                    }
                }

                cursor_x += span_width + H_GAP;
            }

            let group_end_x = (cursor_x - H_GAP).max(group_start_x + CARD_WIDTH);
            if ch_name != "main" {
                channel_boxes.push(ChannelGroupBox {
                    channel: ch_name.clone(),
                    topic: topic_map
                        .get(ch_name.as_str())
                        .copied()
                        .unwrap_or("")
                        .to_string(),
                    bounds: Rect {
                        x: group_start_x - CHANNEL_PAD_X,
                        y: level2_y - CHANNEL_PAD_TOP,
                        width: (group_end_x - group_start_x) + CHANNEL_PAD_X * 2.0,
                        height: (max_bottom - level2_y) + CHANNEL_PAD_TOP + CHANNEL_PAD_BOTTOM,
                    },
                    member_names,
                });
            }
            cursor_x += H_GAP * 0.8;
        }

        // Compute horizontal center for Level 0 (Coordinator + Narrator + Monitor)
        let total_span_center = if nodes.is_empty() {
            420.0
        } else {
            let min_x = nodes
                .values()
                .map(|n| n.bounds.x)
                .fold(f32::INFINITY, f32::min);
            let max_x = nodes
                .values()
                .map(|n| n.bounds.x + n.bounds.width)
                .fold(f32::NEG_INFINITY, f32::max);
            (min_x + max_x) * 0.5
        };

        let coord_x = (total_span_center - CARD_WIDTH * 0.5).max(80.0 + CARD_WIDTH + H_GAP);
        let level0_y = 48.0;

        for a in &visible_agents {
            match a.kind {
                AgentKind::Coordinator => {
                    nodes.insert(
                        a.name.clone(),
                        PositionedNode {
                            name: a.name.clone(),
                            kind: a.kind,
                            level: 0,
                            primary_channel: "main".into(),
                            bounds: Rect {
                                x: coord_x,
                                y: level0_y,
                                width: CARD_WIDTH,
                                height: CARD_HEIGHT,
                            },
                        },
                    );
                }
                AgentKind::Narrator => {
                    nodes.insert(
                        a.name.clone(),
                        PositionedNode {
                            name: a.name.clone(),
                            kind: a.kind,
                            level: 0,
                            primary_channel: "main".into(),
                            bounds: Rect {
                                x: (coord_x - CARD_WIDTH - H_GAP * 1.2).max(24.0),
                                y: level0_y,
                                width: CARD_WIDTH,
                                height: CARD_HEIGHT,
                            },
                        },
                    );
                }
                AgentKind::Monitor => {
                    nodes.insert(
                        a.name.clone(),
                        PositionedNode {
                            name: a.name.clone(),
                            kind: a.kind,
                            level: 0,
                            primary_channel: "main".into(),
                            bounds: Rect {
                                x: coord_x + CARD_WIDTH + H_GAP * 1.2,
                                y: level0_y,
                                width: CARD_WIDTH,
                                height: CARD_HEIGHT,
                            },
                        },
                    );
                }
                _ => {}
            }
        }

        // Build solid hierarchy edges
        let mut edges = Vec::new();
        for a in &visible_agents {
            let Some(parent_name) = a.parent.as_deref() else {
                continue;
            };
            let (Some(from_node), Some(to_node)) = (nodes.get(parent_name), nodes.get(&a.name))
            else {
                continue;
            };

            let (p0, p3) = if from_node.level == to_node.level {
                // Governance side links from Coordinator
                if to_node.bounds.x < from_node.bounds.x {
                    (from_node.bounds.left_center(), to_node.bounds.right_center())
                } else {
                    (from_node.bounds.right_center(), to_node.bounds.left_center())
                }
            } else {
                (
                    from_node.bounds.bottom_center(),
                    to_node.bounds.top_center(),
                )
            };

            let (p1, p2) = cubic_control_points(p0, p3, from_node.level == to_node.level);
            edges.push(BezierEdge {
                from: parent_name.to_string(),
                to: a.name.clone(),
                kind: EdgeKind::Hierarchy,
                label: None,
                seq: None,
                p0,
                p1,
                p2,
                p3,
            });
        }

        // Build animated dashed cyan `@mention` beams from the most recent board messages
        for msg in recent_messages.iter().rev().take(8) {
            let Some(from_node) = nodes.get(&msg.author) else {
                continue;
            };
            for target in &msg.mentions {
                if target == "all" || target == &msg.author {
                    continue;
                }
                let Some(to_node) = nodes.get(target) else {
                    continue;
                };
                let p0 = from_node.bounds.center();
                let p3 = to_node.bounds.center();
                let (p1, p2) = cubic_control_points(p0, p3, true);
                let pill = format!("@{} #{}", target, msg.seq);
                edges.push(BezierEdge {
                    from: msg.author.clone(),
                    to: target.clone(),
                    kind: EdgeKind::Mention,
                    label: Some(pill),
                    seq: Some(msg.seq),
                    p0,
                    p1,
                    p2,
                    p3,
                });
            }
        }

        let content_bounds = compute_bounding_box(&nodes, &channel_boxes);

        OrganogramLayout {
            nodes,
            channel_boxes,
            edges,
            content_bounds,
        }
    }
}

fn primary_channel(agent: &AgentNode) -> &str {
    agent
        .channels
        .iter()
        .find(|c| c.as_str() != "main")
        .map(String::as_str)
        .unwrap_or("main")
}

fn cubic_control_points(p0: Point, p3: Point, horizontal: bool) -> (Point, Point) {
    if horizontal {
        let mid_x = (p0.x + p3.x) * 0.5;
        let arc_y = (p0.y + p3.y) * 0.5 - 28.0;
        (Point { x: mid_x, y: arc_y }, Point { x: mid_x, y: arc_y })
    } else {
        let mid_y = (p0.y + p3.y) * 0.5;
        (Point { x: p0.x, y: mid_y }, Point { x: p3.x, y: mid_y })
    }
}

fn compute_bounding_box(
    nodes: &HashMap<String, PositionedNode>,
    boxes: &[ChannelGroupBox],
) -> Rect {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for n in nodes.values() {
        min_x = min_x.min(n.bounds.x);
        min_y = min_y.min(n.bounds.y);
        max_x = max_x.max(n.bounds.x + n.bounds.width);
        max_y = max_y.max(n.bounds.y + n.bounds.height);
    }
    for b in boxes {
        min_x = min_x.min(b.bounds.x);
        min_y = min_y.min(b.bounds.y);
        max_x = max_x.max(b.bounds.x + b.bounds.width);
        max_y = max_y.max(b.bounds.y + b.bounds.height);
    }

    if !min_x.is_finite() {
        return Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
    }

    Rect {
        x: min_x - 40.0,
        y: min_y - 40.0,
        width: (max_x - min_x) + 80.0,
        height: (max_y - min_y) + 80.0,
    }
}
