//! The server's added blocks and items ([`soulshale_data::content`]) in the configuration
//! phase: a client with `NeoForge` and the same mods gets their ids, any other is refused.
//! Without added content none of this runs.
//!
//! `NeoForge` clients accept registry ids (`neoforge:frozen_registry…`) from every server: those
//! channels are optional, so they need no negotiation. The server therefore does not ask for
//! the client's channels (`neoforge:register`). A client that is asked takes the server for
//! `NeoForge`: it leaves its synced configs unloaded until the server sends them (reading one
//! throws), checks gliding by an attribute instead of the elytra, and reads a position behind the
//! block of every block particle. Unasked it does all of that as on a Vanilla server, and
//! leaves by itself if one of its mods needs a `NeoForge` server.
//!
//! 1. The server sends brand and features, then announces that it reads
//!    [`SYNC_COMPLETED`] (a client only sends on announced channels) and a ping. The client
//!    prepares its network on the brand, or on the features if a proxy delays the brand;
//!    registry ids that came before would disconnect it.
//! 2. On the pong the server sends the ids of blocks and items and a second ping.
//! 3. The client answers [`SYNC_COMPLETED`], or disconnects and names what it lacks. A client
//!    that only answers the ping does not know the ids: it is refused.
//!
//! A client drops its own entries of a registry that the server does not list, so only the
//! registries the server knows completely are sent: `NeoForge` itself adds to others
//! (attributes, command arguments, slot displays). In those Vanilla's entries come first with
//! Vanilla's ids. The ids of block states follow from the order of the blocks.

use super::configure::Task;
use super::{Conn, Result, kick};
use soulshale_data::registry::{self, Registry};
use soulshale_protocol::SharedPacket;
use soulshale_protocol::codec::{write_len, write_str, write_varint};
use soulshale_protocol::frame::encode_body;
use soulshale_protocol::packets::configuration::clientbound::{CustomPayload, Ping};
use soulshale_protocol::text::Component;
use soulshale_protocol::types::{Identifier, RawBytes};
use std::sync::{Arc, OnceLock};

/// Ends the registry ids; the client answers with the same payload once it uses them.
pub(super) const SYNC_COMPLETED: &str = "neoforge:frozen_registry_sync_completed";
/// The names of the registries that follow.
const SYNC_START: &str = "neoforge:frozen_registry_sync_start";
/// The ids of one registry.
const SYNC_REGISTRY: &str = "neoforge:frozen_registry";

/// The registries that can have added entries.
const REGISTRIES: [&Registry; 2] = [&registry::BLOCK, &registry::ITEM];

/// Ping ids unlikely to be a plugin's.
const READY: i32 = 0x534c_0001;
const SYNCED: i32 = 0x534c_0002;

/// Namespaces a refusal names.
const NAMED_MODS: usize = 5;

/// Whether the server has blocks or items Vanilla lacks.
fn has_added_content() -> bool {
    use soulshale_data::{block::BLOCK_COUNT, content, item::ITEMS};
    content::block_count() > BLOCK_COUNT || content::item_count() > ITEMS.len()
}

/// `FrozenRegistrySyncStartPayload`: the names of the registries.
fn sync_start(names: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    write_len(&mut out, names.len());
    for name in names {
        write_str(&mut out, name);
    }
    out
}

/// `FrozenRegistryPayload`: the registry's name, its ids with their entries in ascending
/// order, and its aliases (none).
fn frozen_registry(name: &str, entries: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    write_str(&mut out, name);
    write_len(&mut out, entries.len());
    for (id, entry) in (0i32..).zip(entries) {
        write_varint(&mut out, id);
        write_str(&mut out, entry);
    }
    write_len(&mut out, 0);
    out
}

fn payload(channel: &str, data: Vec<u8>) -> Result<Arc<SharedPacket>> {
    Ok(Arc::new(SharedPacket::new(encode_body(&CustomPayload {
        channel: Identifier::new(channel)?,
        data: RawBytes(data),
    }))))
}

/// The packets with the ids of every registry in [`REGISTRIES`], encoded once: content does not
/// change while the server runs.
fn sync_packets() -> Result<&'static [Arc<SharedPacket>]> {
    static PACKETS: OnceLock<Vec<Arc<SharedPacket>>> = OnceLock::new();
    if let Some(packets) = PACKETS.get() {
        return Ok(packets);
    }
    let names = REGISTRIES.map(|r| r.name);
    let mut packets = vec![payload(SYNC_START, sync_start(&names))?];
    for registry in REGISTRIES {
        let entries: Vec<&str> = registry.names().collect();
        packets.push(payload(
            SYNC_REGISTRY,
            frozen_registry(registry.name, &entries),
        )?);
    }
    packets.push(payload(SYNC_COMPLETED, Vec::new())?);
    Ok(PACKETS.get_or_init(|| packets))
}

/// What a client without the server's content is told.
fn refusal() -> Component {
    let mut mods: Vec<&str> = Vec::new();
    for name in REGISTRIES.into_iter().flat_map(Registry::names) {
        let namespace = name
            .split_once(':')
            .map_or(name, |(namespace, _)| namespace);
        if namespace != "minecraft" && !mods.contains(&namespace) {
            mods.push(namespace);
        }
    }
    let more = if mods.len() > NAMED_MODS { ", ..." } else { "" };
    mods.truncate(NAMED_MODS);
    Component::text(format!(
        "This server has blocks and items from mods ({}{more}). To join, use Minecraft: Java \
         Edition {} with NeoForge and the same mods.",
        mods.join(", "),
        soulshale_protocol::VERSION_ID
    ))
}

impl Conn {
    /// Whether the client has to learn the ids of added content. A client that cannot is
    /// refused: a Bedrock player and one of another version (their translations only know
    /// Vanilla's ids).
    pub(super) fn syncs_content(&self) -> Result<bool> {
        if self.in_process || !has_added_content() {
            return Ok(false);
        }
        if !self.java || self.adapter.is_some() {
            return Err(self.lacks_content());
        }
        Ok(true)
    }

    /// Prepares the client for the ids of added content.
    pub(super) fn announce_content(&self) -> Task {
        self.out.send(&CustomPayload {
            channel: Identifier::vanilla("register"),
            data: RawBytes(SYNC_COMPLETED.as_bytes().to_vec()),
        });
        self.out.send(&Ping { id: READY });
        Task::ContentReady
    }

    /// The answer to a ping while `task` is waited for; the task to wait for now.
    pub(super) fn content_pong(&self, id: i32, task: Task) -> Result<Task> {
        match (task, id) {
            (Task::ContentReady, READY) => {
                for packet in sync_packets()? {
                    self.out.send_shared(packet);
                }
                self.out.send(&Ping { id: SYNCED });
                Ok(Task::ContentSync)
            }
            (Task::ContentSync, SYNCED) => Err(self.lacks_content()),
            _ => Ok(task),
        }
    }

    fn lacks_content(&self) -> super::End {
        log::info!(
            "{} refused: it cannot show the server's added blocks and items",
            self.shown()
        );
        kick(refusal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_match_the_wire_format() {
        // A list of identifiers: count, then length and text of each.
        assert_eq!(sync_start(&["a:b", "c:de"]), b"\x02\x03a:b\x04c:de");
        // Name, the map of ids to names, and an empty map of aliases.
        assert_eq!(
            frozen_registry("m:r", &["m:x", "n:yz"]),
            b"\x03m:r\x02\x00\x03m:x\x01\x04n:yz\x00"
        );
        // Ids and counts are varints: entry 128 is `80 01`.
        let entries = vec!["a:b"; 129];
        let body = frozen_registry("m:r", &entries);
        assert!(body.starts_with(b"\x03m:r\x81\x01\x00\x03a:b\x01\x03a:b"));
        assert!(body.ends_with(b"\x7f\x03a:b\x80\x01\x03a:b\x00"));
    }

    #[test]
    fn vanilla_content_needs_no_sync() {
        assert!(!has_added_content());
    }
}
