use crate::error::{Result, SwarmError};
use crate::models::{BoardMessage, Channel, SwarmEvent};
use chrono::{DateTime, Utc};
use regex::Regex;
use rusqlite::{params, Connection};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Default)]
pub struct BoardFilter {
    pub since: u64,
    /// `None` = caller's subscribed channels + `main`, `Some("*")` = all channels, `Some(ch)` = one channel.
    pub channel: Option<String>,
    pub subscribed_channels: Vec<String>,
}

/// Persistent SQLite-backed Message Board with zero-polling `swarm_wait` and Time-Travel event log.
pub struct MessageBoard {
    conn: Mutex<Connection>,
    msg_tx: broadcast::Sender<BoardMessage>,
    event_tx: broadcast::Sender<(u64, SwarmEvent)>,
}

impl MessageBoard {
    /// Opens (or creates) a SQLite Message Board at `path`.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Creates an in-memory SQLite Message Board (ideal for unit tests).
    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS channels (
                name TEXT PRIMARY KEY,
                topic TEXT NOT NULL,
                creator TEXT NOT NULL,
                subscribers_json TEXT NOT NULL,
                archived INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS messages (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                channel TEXT NOT NULL,
                author TEXT NOT NULL,
                text TEXT NOT NULL,
                mentions_json TEXT NOT NULL,
                channel_mentions_json TEXT NOT NULL,
                is_done INTEGER NOT NULL DEFAULT 0,
                is_stall INTEGER NOT NULL DEFAULT 0,
                timestamp TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS replay_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                at_seq INTEGER NOT NULL,
                event_json TEXT NOT NULL,
                timestamp TEXT NOT NULL
            );
            "#,
        )?;

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO channels (name, topic, creator, subscribers_json, archived, created_at)
             VALUES ('main', 'Swarm-wide decisions, cross-area asks, and final results', 'coordinator', '[]', 0, ?1)",
            params![now],
        )?;

        let (msg_tx, _) = broadcast::channel(512);
        let (event_tx, _) = broadcast::channel(1024);

        Ok(Self {
            conn: Mutex::new(conn),
            msg_tx,
            event_tx,
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<(u64, SwarmEvent)> {
        self.event_tx.subscribe()
    }

    pub fn head_seq(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        let seq: i64 = conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM messages",
            [],
            |row| row.get(0),
        )?;
        Ok(seq as u64)
    }

    pub fn record_event(&self, event: SwarmEvent) -> Result<u64> {
        let at_seq = self.head_seq()?;
        let json = serde_json::to_string(&event)?;
        let now = Utc::now().to_rfc3339();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO replay_events (at_seq, event_json, timestamp) VALUES (?1, ?2, ?3)",
                params![at_seq as i64, json, now],
            )?;
        }
        let _ = self.event_tx.send((at_seq, event));
        Ok(at_seq)
    }

    pub fn load_events_up_to(&self, target_seq: u64) -> Result<Vec<(u64, SwarmEvent)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT at_seq, event_json FROM replay_events WHERE at_seq <= ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![target_seq as i64], |row| {
            let seq: i64 = row.get(0)?;
            let json: String = row.get(1)?;
            Ok((seq as u64, json))
        })?;

        let mut out = Vec::new();
        for row in rows {
            let (seq, json) = row?;
            let ev: SwarmEvent = serde_json::from_str(&json)?;
            out.push((seq, ev));
        }
        Ok(out)
    }

    pub fn create_channel(&self, name: &str, topic: &str, creator: &str) -> Result<Channel> {
        let clean = name.trim().trim_start_matches('#').to_lowercase();
        if clean.is_empty() || clean == "main" || clean == "*" {
            return Err(SwarmError::ChannelAlreadyExists(clean));
        }
        let now = Utc::now();
        {
            let conn = self.conn.lock().unwrap();
            let exists: i64 = conn.query_row(
                "SELECT COUNT(1) FROM channels WHERE name = ?1",
                params![clean],
                |r| r.get(0),
            )?;
            if exists > 0 {
                return Err(SwarmError::ChannelAlreadyExists(clean));
            }
            conn.execute(
                "INSERT INTO channels (name, topic, creator, subscribers_json, archived, created_at)
                 VALUES (?1, ?2, ?3, '[]', 0, ?4)",
                params![clean, topic, creator, now.to_rfc3339()],
            )?;
        }
        let channel = Channel {
            name: clean,
            topic: topic.to_string(),
            creator: creator.to_string(),
            subscribers: vec![],
            archived: false,
            created_at: now,
        };
        self.record_event(SwarmEvent::ChannelCreated {
            channel: channel.clone(),
        })?;
        Ok(channel)
    }

    pub fn set_subscription(&self, channel_name: &str, agent: &str, subscribe: bool) -> Result<()> {
        let clean = channel_name.trim_start_matches('#');
        let mut channel = self.get_channel(clean)?;
        if channel.archived && subscribe {
            return Err(SwarmError::ChannelArchived(clean.to_string()));
        }
        if subscribe {
            if !channel.subscribers.iter().any(|s| s == agent) {
                channel.subscribers.push(agent.to_string());
            }
        } else {
            channel.subscribers.retain(|s| s != agent);
        }
        let json = serde_json::to_string(&channel.subscribers)?;
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE channels SET subscribers_json = ?1 WHERE name = ?2",
                params![json, clean],
            )?;
        }
        self.record_event(SwarmEvent::ChannelMembershipChanged {
            channel: clean.to_string(),
            agent: agent.to_string(),
            subscribed: subscribe,
        })?;
        Ok(())
    }

    pub fn archive_channel(&self, channel_name: &str) -> Result<()> {
        let clean = channel_name.trim_start_matches('#');
        if clean == "main" {
            return Err(SwarmError::PermissionDenied(
                "cannot archive 'main' channel".into(),
            ));
        }
        let _ = self.get_channel(clean)?;
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE channels SET archived = 1 WHERE name = ?1",
                params![clean],
            )?;
        }
        self.record_event(SwarmEvent::ChannelArchived {
            channel: clean.to_string(),
        })?;
        Ok(())
    }

    pub fn get_channel(&self, channel_name: &str) -> Result<Channel> {
        let clean = channel_name.trim_start_matches('#');
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT name, topic, creator, subscribers_json, archived, created_at FROM channels WHERE name = ?1",
        )?;
        let mut rows = stmt.query(params![clean])?;
        if let Some(row) = rows.next()? {
            let subs_json: String = row.get(3)?;
            let archived: i64 = row.get(4)?;
            let created_str: String = row.get(5)?;
            Ok(Channel {
                name: row.get(0)?,
                topic: row.get(1)?,
                creator: row.get(2)?,
                subscribers: serde_json::from_str(&subs_json)?,
                archived: archived != 0,
                created_at: DateTime::parse_from_rfc3339(&created_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            })
        } else {
            Err(SwarmError::ChannelNotFound(clean.to_string()))
        }
    }

    pub fn list_channels(&self) -> Result<Vec<Channel>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT name, topic, creator, subscribers_json, archived, created_at FROM channels ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let subs_json: String = row.get(3)?;
            let archived: i64 = row.get(4)?;
            let created_str: String = row.get(5)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                subs_json,
                archived != 0,
                created_str,
            ))
        })?;

        let mut out = Vec::new();
        for r in rows {
            let (name, topic, creator, subs_json, archived, created_str) = r?;
            out.push(Channel {
                name,
                topic,
                creator,
                subscribers: serde_json::from_str(&subs_json)?,
                archived,
                created_at: DateTime::parse_from_rfc3339(&created_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            });
        }
        Ok(out)
    }

    /// Posts a message to `channel` (defaults to `"main"`), parsing `@mentions`, `@#channel`, `[done]`, and `[stall]`.
    pub fn post_message(
        &self,
        channel: Option<&str>,
        author: &str,
        text: &str,
    ) -> Result<BoardMessage> {
        let ch_name = channel.unwrap_or("main").trim_start_matches('#');
        let ch = self.get_channel(ch_name)?;
        if ch.archived {
            return Err(SwarmError::ChannelArchived(ch_name.to_string()));
        }

        let (mentions, channel_mentions) = parse_mentions(text)?;
        let is_done = has_leading_tag(text, "[done]");
        let is_stall = has_leading_tag(text, "[stall]");
        let now = Utc::now();

        let seq = {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO messages (channel, author, text, mentions_json, channel_mentions_json, is_done, is_stall, timestamp)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    ch_name,
                    author,
                    text,
                    serde_json::to_string(&mentions)?,
                    serde_json::to_string(&channel_mentions)?,
                    if is_done { 1 } else { 0 },
                    if is_stall { 1 } else { 0 },
                    now.to_rfc3339(),
                ],
            )?;
            conn.last_insert_rowid() as u64
        };

        let msg = BoardMessage {
            seq,
            channel: ch_name.to_string(),
            author: author.to_string(),
            text: text.to_string(),
            mentions,
            channel_mentions,
            is_done,
            is_stall,
            timestamp: now,
        };

        self.record_event(SwarmEvent::MessagePosted {
            message: msg.clone(),
        })?;
        let _ = self.msg_tx.send(msg.clone());
        Ok(msg)
    }

    pub fn read_board(&self, filter: &BoardFilter) -> Result<Vec<BoardMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT seq, channel, author, text, mentions_json, channel_mentions_json, is_done, is_stall, timestamp
             FROM messages WHERE seq > ?1 ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![filter.since as i64], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)? != 0,
                row.get::<_, i64>(7)? != 0,
                row.get::<_, String>(8)?,
            ))
        })?;

        let mut out = Vec::new();
        for r in rows {
            let (seq, channel, author, text, m_json, cm_json, is_done, is_stall, ts_str) = r?;
            let visible = match filter.channel.as_deref() {
                Some("*") => true,
                Some(ch) => channel == ch.trim_start_matches('#'),
                None => {
                    channel == "main"
                        || filter.subscribed_channels.iter().any(|c| c == &channel)
                }
            };
            if !visible {
                continue;
            }
            out.push(BoardMessage {
                seq,
                channel,
                author,
                text,
                mentions: serde_json::from_str(&m_json)?,
                channel_mentions: serde_json::from_str(&cm_json)?,
                is_done,
                is_stall,
                timestamp: DateTime::parse_from_rfc3339(&ts_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            });
        }
        Ok(out)
    }

    /// Zero-polling `swarm_wait`: sleeps asynchronously until a relevant message with `seq > since` arrives.
    pub async fn swarm_wait(
        &self,
        agent_name: &str,
        subscribed_channels: &[String],
        since: u64,
        mentions_only: bool,
    ) -> Result<BoardMessage> {
        // Subscribe BEFORE checking backlog so we never miss a concurrent post.
        let mut rx = self.msg_tx.subscribe();

        let backlog = self.read_board(&BoardFilter {
            since,
            channel: Some("*".into()),
            subscribed_channels: subscribed_channels.to_vec(),
        })?;
        for msg in backlog {
            if should_wake(agent_name, subscribed_channels, &msg, mentions_only) {
                return Ok(msg);
            }
        }

        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if msg.seq > since
                        && should_wake(agent_name, subscribed_channels, &msg, mentions_only)
                    {
                        return Ok(msg);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let catchup = self.read_board(&BoardFilter {
                        since,
                        channel: Some("*".into()),
                        subscribed_channels: subscribed_channels.to_vec(),
                    })?;
                    if let Some(msg) = catchup
                        .into_iter()
                        .find(|m| should_wake(agent_name, subscribed_channels, m, mentions_only))
                    {
                        return Ok(msg);
                    }
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(SwarmError::AgentKilled(agent_name.to_string()));
                }
            }
        }
    }
}

/// Evaluates whether a `BoardMessage` should wake up `agent_name`.
pub fn should_wake(
    agent_name: &str,
    subscribed_channels: &[String],
    msg: &BoardMessage,
    mentions_only: bool,
) -> bool {
    if msg.author == agent_name {
        return false;
    }

    // Direct @name, numbered group prefix (@parser wakes @parser-1), or @all crosses channels.
    let directly_mentioned = msg.mentions.iter().any(|m| {
        m == "all"
            || m == agent_name
            || agent_name
                .strip_prefix(m)
                .is_some_and(|rest| rest.starts_with('-') && rest[1..].chars().all(|c| c.is_ascii_digit()))
    });
    if directly_mentioned {
        return true;
    }

    // @#channel wakes every subscriber of that channel (plus coordinator/narrator/monitor).
    let channel_mentioned = msg.channel_mentions.iter().any(|ch| {
        agent_name == "coordinator"
            || agent_name.starts_with("narrator")
            || agent_name.starts_with("monitor")
            || subscribed_channels.iter().any(|s| s == ch)
    });
    if channel_mentioned {
        return true;
    }

    if !mentions_only {
        return msg.channel == "main"
            || agent_name == "coordinator"
            || subscribed_channels.iter().any(|s| s == &msg.channel);
    }

    false
}

/// Parses `@mentions` and `@#channel` mentions from message text.
/// Refuses `@#main` per Swarm protocol (must use `@all`).
pub fn parse_mentions(text: &str) -> Result<(Vec<String>, Vec<String>)> {
    static RE_CHANNEL: OnceLock<Regex> = OnceLock::new();
    static RE_USER: OnceLock<Regex> = OnceLock::new();

    let re_ch = RE_CHANNEL.get_or_init(|| Regex::new(r"(?:^|[\s(])@#([a-z0-9][a-z0-9_-]{0,23})").unwrap());
    let re_usr = RE_USER.get_or_init(|| Regex::new(r"(?:^|[\s(])@([a-z0-9][a-z0-9_-]{0,23})").unwrap());

    let mut ch_mentions = Vec::new();
    for cap in re_ch.captures_iter(text) {
        let ch = cap[1].to_string();
        if ch == "main" {
            return Err(SwarmError::MainChannelMentionRefused);
        }
        if !ch_mentions.contains(&ch) {
            ch_mentions.push(ch);
        }
    }

    let mut mentions = Vec::new();
    for cap in re_usr.captures_iter(text) {
        let u = cap[1].to_string();
        if !mentions.contains(&u) {
            mentions.push(u);
        }
    }

    Ok((mentions, ch_mentions))
}

/// Checks whether a message begins with `tag` (e.g. `[done]` or `[stall]`), optionally preceded by `@mentions`.
/// This distinguishes real completion/stall posts (`@verifier [done] Fixed`) from prose instructions (`Post [done] when ready`).
pub fn has_leading_tag(text: &str, tag: &str) -> bool {
    let mut rest = text.trim_start();
    while rest.starts_with('@') {
        match rest.find(char::is_whitespace) {
            Some(idx) => rest = rest[idx..].trim_start(),
            None => return false,
        }
    }
    rest.starts_with(tag)
}
