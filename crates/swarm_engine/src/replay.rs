use crate::board::MessageBoard;
use crate::error::Result;
use crate::models::{AgentNode, AgentState, BoardMessage, Channel, SwarmEvent, SwarmSnapshot};
use std::collections::BTreeMap;

/// Time-Travel Replay engine: deterministically reconstructs the full organogram state at any `#seq`.
pub struct ReplayEngine;

impl ReplayEngine {
    pub fn snapshot_at(
        board: &MessageBoard,
        target_seq: u64,
        budget_cap_usd: Option<f64>,
    ) -> Result<SwarmSnapshot> {
        let events = board.load_events_up_to(target_seq)?;
        let mut title = String::from("Untitled Swarm");
        let mut agents: BTreeMap<String, AgentNode> = BTreeMap::new();
        let mut channels: BTreeMap<String, Channel> = BTreeMap::new();
        let mut messages: Vec<BoardMessage> = Vec::new();
        let mut total_cost_usd = 0.0_f64;

        for (_, ev) in events {
            match ev {
                SwarmEvent::TitleChanged { title: t } => title = t,
                SwarmEvent::AgentAdded { agent } => {
                    agents.insert(agent.name.clone(), agent);
                }
                SwarmEvent::AgentStateChanged {
                    name,
                    state,
                    activity,
                } => {
                    if let Some(a) = agents.get_mut(&name) {
                        a.state = state;
                        a.current_activity = activity;
                    }
                }
                SwarmEvent::AgentModelSwitched {
                    name, to_model, ..
                } => {
                    if let Some(a) = agents.get_mut(&name) {
                        a.model = to_model;
                    }
                }
                SwarmEvent::AgentQuotaChanged { name, quota_status } => {
                    if let Some(a) = agents.get_mut(&name) {
                        a.quota_status = quota_status;
                    }
                }
                SwarmEvent::AgentCostUpdated {
                    name,
                    input_tokens,
                    output_tokens,
                    cost_usd,
                    session_total_usd,
                } => {
                    if let Some(a) = agents.get_mut(&name) {
                        a.input_tokens = input_tokens;
                        a.output_tokens = output_tokens;
                        a.cost_usd = cost_usd;
                    }
                    total_cost_usd = session_total_usd;
                }
                SwarmEvent::AgentMcpUpdated { name, allowed_mcps } => {
                    if let Some(a) = agents.get_mut(&name) {
                        a.allowed_mcps = allowed_mcps;
                    }
                }
                SwarmEvent::AgentKilled { name } => {
                    if let Some(a) = agents.get_mut(&name) {
                        a.state = AgentState::Killed;
                        a.current_activity = None;
                    }
                }
                SwarmEvent::ChannelCreated { channel } => {
                    channels.insert(channel.name.clone(), channel);
                }
                SwarmEvent::ChannelMembershipChanged {
                    channel,
                    agent,
                    subscribed,
                } => {
                    if let Some(c) = channels.get_mut(&channel) {
                        if subscribed {
                            if !c.subscribers.contains(&agent) {
                                c.subscribers.push(agent.clone());
                            }
                        } else {
                            c.subscribers.retain(|s| s != &agent);
                        }
                    }
                    if let Some(a) = agents.get_mut(&agent) {
                        if subscribed {
                            if !a.channels.contains(&channel) {
                                a.channels.push(channel);
                            }
                        } else {
                            a.channels.retain(|c| c != &channel);
                        }
                    }
                }
                SwarmEvent::ChannelArchived { channel } => {
                    if let Some(c) = channels.get_mut(&channel) {
                        c.archived = true;
                    }
                }
                SwarmEvent::MessagePosted { message } => {
                    if message.seq <= target_seq {
                        messages.push(message);
                    }
                }
            }
        }

        Ok(SwarmSnapshot {
            at_seq: target_seq,
            title,
            agents: agents.into_values().collect(),
            channels: channels.into_values().collect(),
            recent_messages: messages,
            total_cost_usd,
            budget_cap_usd,
        })
    }
}
