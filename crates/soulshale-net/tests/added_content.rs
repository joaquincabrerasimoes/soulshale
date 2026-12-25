//! Joining a server with added blocks and items. Content is installed once per process, so
//! these tests have a file of their own and share it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may unwrap, panic, index and do unchecked arithmetic on the values they build"
)]

mod common;

use common::Client;
use soulshale_data::block::{BLOCK_COUNT, BlockId, ids};
use soulshale_data::content::{BlockDef, Content, ItemDef, PropertyDef};
use soulshale_data::item::{ITEMS, ItemId};
use soulshale_net::{Arrivals, NetConfig, Network, VirtualConnection};
use soulshale_protocol::client::{ClientError, TestClient};
use soulshale_protocol::codec::Reader;
use soulshale_protocol::frame::encode_body;
use soulshale_protocol::packets::configuration::serverbound as csb;
use soulshale_protocol::packets::handshake::{Intent, Intention};
use soulshale_protocol::packets::login::{Hello, LoginAcknowledged};
use soulshale_protocol::packets::play::{clientbound as pcb, serverbound as psb};
use soulshale_protocol::sets::ClientboundConfiguration as Cfg;
use soulshale_protocol::types::{GameProfile, Identifier, RawBytes, Uuid};
use soulshale_protocol::{Packet, client::ClientResult};
use std::net::TcpStream;
use std::sync::Once;
use std::time::Duration;

const COMPLETED: &str = "neoforge:frozen_registry_sync_completed";
const REFUSAL: &str = "This server has blocks and items from mods (rustytest). To join, use \
                       Minecraft: Java Edition ";

fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut content = Content::new();
        let stone = ids::STONE.default_state();
        for (name, properties) in [
            ("rustytest:tin_block", Vec::new()),
            (
                "rustytest:lamp",
                vec![PropertyDef {
                    name: "lit".into(),
                    values: vec!["true".into(), "false".into()],
                    default: "false".into(),
                }],
            ),
        ] {
            let block = content
                .block(&BlockDef {
                    properties,
                    ..BlockDef::new(name, stone)
                })
                .expect("block");
            let like = ItemId(ids::STONE.info().item);
            content
                .item(&ItemDef {
                    block: Some(block),
                    ..ItemDef::new(name, like)
                })
                .expect("item");
        }
        content.install().expect("installed once");
    });
}

fn start(config: NetConfig) -> (Network, Arrivals) {
    install();
    common::start(config)
}

fn recv(client: &mut Client) -> Cfg {
    Cfg::decode(&client.recv_raw().expect("packet")).expect("decodes")
}

fn payload(client: &mut Client, channel: &str) -> Vec<u8> {
    match recv(client) {
        Cfg::CustomPayload(p) => {
            assert_eq!(p.channel.as_str(), channel);
            p.data.0
        }
        other => panic!("{channel} expected, not {}", other.name()),
    }
}

fn ping(client: &mut Client) -> i32 {
    match recv(client) {
        Cfg::Ping(p) => p.id,
        other => panic!("a ping expected, not {}", other.name()),
    }
}

fn send_payload(client: &mut Client, channel: &str, data: &[u8]) {
    let channel = Identifier::new(channel).expect("identifier");
    let data = RawBytes(data.to_vec());
    client
        .send(&csb::CustomPayload { channel, data })
        .expect("send");
}

/// The packets before the first ping, which prepare a `NeoForge` client; the ping's id.
fn prepared(client: &mut Client) -> i32 {
    assert_eq!(payload(client, "minecraft:brand"), b"\x04Test");
    assert_eq!(payload(client, "minecraft:register"), b"my:chan");
    assert!(matches!(recv(client), Cfg::UpdateEnabledFeatures(_)));
    assert_eq!(
        payload(client, "minecraft:register"),
        COMPLETED.as_bytes(),
        "a client sends only on channels the server announced"
    );
    ping(client)
}

/// Reads one registry like the client: name, ids in ascending order and no aliases.
fn registry(client: &mut Client) -> (String, Vec<String>) {
    let data = payload(client, "neoforge:frozen_registry");
    let mut r = Reader::new(&data);
    let name = r.string(32767).expect("name").to_owned();
    let count = r.varint().expect("count");
    let entries = (0..count)
        .map(|id| {
            assert_eq!(r.varint().expect("id"), id);
            r.string(32767).expect("entry").to_owned()
        })
        .collect();
    assert_eq!(r.varint().expect("aliases"), 0);
    assert_eq!(r.rest(), b"");
    (name, entries)
}

/// The ids of all registries up to the second ping, whose id is returned.
fn synced(client: &mut Client) -> i32 {
    // Two names: 15 and 14 characters.
    assert_eq!(
        payload(client, "neoforge:frozen_registry_sync_start"),
        b"\x02\x0fminecraft:block\x0eminecraft:item"
    );
    let (name, blocks) = registry(client);
    assert_eq!(name, "minecraft:block");
    assert_eq!(blocks.len(), BLOCK_COUNT + 2);
    assert_eq!(
        (&*blocks[0], &*blocks[1]),
        ("minecraft:air", "minecraft:stone")
    );
    for (id, name) in (0u16..).zip(&blocks) {
        assert_eq!(BlockId(id).name(), name);
    }
    assert_eq!(
        blocks[BLOCK_COUNT..],
        ["rustytest:tin_block", "rustytest:lamp"]
    );
    let (name, items) = registry(client);
    assert_eq!(name, "minecraft:item");
    assert_eq!(
        items[ITEMS.len()..],
        ["rustytest:tin_block", "rustytest:lamp"]
    );
    assert_eq!(payload(client, COMPLETED), b"");
    ping(client)
}

/// From the known packs into play.
fn finish(client: &mut Client) {
    let Cfg::SelectKnownPacks(p) = recv(client) else {
        panic!("known packs expected");
    };
    client
        .send(&csb::SelectKnownPacks { packs: p.packs })
        .expect("send");
    assert!(matches!(recv(client), Cfg::RegistryData(_)));
    assert!(matches!(recv(client), Cfg::UpdateTags(_)));
    assert!(matches!(recv(client), Cfg::FinishConfiguration(_)));
    client.send(&csb::FinishConfiguration).expect("send");
}

fn refusal(client: &mut Client) -> String {
    match recv(client) {
        Cfg::Disconnect(d) => d.reason.plain(),
        other => panic!("a refusal expected, not {}", other.name()),
    }
}

#[test]
fn a_neoforge_client_gets_the_ids_and_joins() {
    let net = start(NetConfig::default());
    let mut client = common::log_in(&net);
    let ready = prepared(&mut client);
    // What a NeoForge client says of itself on the brand; an early answer to the ids counts
    // for nothing, and nothing follows before the pong.
    send_payload(
        &mut client,
        "minecraft:register",
        b"minecraft:register\0neoforge:frozen_registry\0",
    );
    send_payload(&mut client, COMPLETED, b"");
    client.send(&csb::Pong { id: 77 }).expect("send");
    common::assert_silent(&mut client);

    client.send(&csb::Pong { id: ready }).expect("send");
    let done = synced(&mut client);
    assert_ne!(ready, done);
    common::assert_silent(&mut client);
    send_payload(&mut client, COMPLETED, b"");
    client.send(&csb::Pong { id: done }).expect("send");
    finish(&mut client);
    let joined = net.1.joins.recv().expect("joined");
    assert_eq!(joined.profile.name, "Alice");

    // Back to configuration on the same connection: the client keeps the ids.
    joined.outbound.start_configuration();
    drop(joined);
    let start = client.recv_raw().expect("packet");
    assert_eq!(i32::from(start[0]), pcb::StartConfiguration::ID);
    client
        .send(&psb::ConfigurationAcknowledged)
        .expect("acknowledge");
    assert!(matches!(recv(&mut client), Cfg::FinishConfiguration(_)));
    net.0.shutdown();
}

#[test]
fn a_plain_client_is_refused() {
    let net = start(NetConfig::default());
    let mut client = common::log_in(&net);
    let ready = prepared(&mut client);
    client.send(&csb::Pong { id: ready }).expect("send");
    let done = synced(&mut client);
    client.send(&csb::Pong { id: done }).expect("send");
    let reason = refusal(&mut client);
    assert!(reason.starts_with(REFUSAL), "{reason}");
    assert!(reason.contains("NeoForge"), "{reason}");
    assert!(net.1.joins.try_recv().is_err());

    // The known packs cannot be answered before the ids.
    let mut client = common::log_in(&net);
    prepared(&mut client);
    client
        .send(&csb::SelectKnownPacks { packs: Vec::new() })
        .expect("send");
    assert_eq!(refusal(&mut client), "disconnect.genericReason");
    net.0.shutdown();
}

#[test]
fn a_silent_client_times_out() {
    let net = start(NetConfig {
        configuration_timeout: Duration::from_millis(300),
        ..NetConfig::default()
    });
    let mut client = common::log_in(&net);
    prepared(&mut client);
    assert_eq!(refusal(&mut client), "disconnect.timeout");
    net.0.shutdown();
}

/// A client of an accepted older version, up to the end of the login; the server's next packet.
fn older_client(net: &(Network, Arrivals), protocol_version: i32) -> ClientResult<Vec<u8>> {
    let stream = TcpStream::connect(net.0.local_addr())?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut client = TestClient::new(stream);
    client.send(&Intention {
        protocol_version,
        host: "localhost".into(),
        port: 25565,
        intent: Intent::Login,
    })?;
    client.send(&Hello {
        name: "Alice".into(),
        profile_id: Uuid::offline("Alice"),
    })?;
    let login = net.1.logins.recv_timeout(Duration::from_secs(10));
    login
        .map_err(|_| ClientError::Unexpected("no login"))?
        .admit(false);
    // `login_finished` in the client's version.
    client.recv_raw()?;
    client.send(&LoginAcknowledged)?;
    client.recv_raw()
}

#[test]
fn older_versions_are_refused_before_anything_else() {
    let accepted = soulshale_multiversion::Accepted::all();
    let Some(version) = accepted.versions().first().map(|v| v.protocol) else {
        return;
    };
    let net = start(NetConfig {
        multiversion: accepted,
        ..NetConfig::default()
    });
    let packet = older_client(&net, version).expect("packet");
    let text = String::from_utf8_lossy(&packet);
    assert!(text.contains(REFUSAL), "{text}");
    net.0.shutdown();
}

/// The first configuration packet of a virtual connection.
fn virtual_client(net: &(Network, Arrivals), mut conn: VirtualConnection) -> Cfg {
    let send = |body| conn.to_server.blocking_send(body).expect("open");
    send(encode_body(&Intention {
        protocol_version: soulshale_protocol::PROTOCOL_VERSION,
        host: "localhost".into(),
        port: 25565,
        intent: Intent::Login,
    }));
    send(encode_body(&Hello {
        name: "Bob".into(),
        profile_id: Uuid::offline("Bob"),
    }));
    net.1.logins.recv().expect("login").admit(false);
    send(encode_body(&LoginAcknowledged));
    // `login_finished` comes first; skip to the first packet that tells the connections apart.
    conn.from_server.blocking_recv().expect("login_finished");
    loop {
        let body = conn.from_server.blocking_recv().expect("packet");
        let packet = Cfg::decode(&body).expect("decodes");
        if !matches!(
            packet,
            Cfg::CustomPayload(_) | Cfg::UpdateEnabledFeatures(_)
        ) {
            return packet;
        }
    }
}

#[test]
fn bedrock_players_are_refused_and_in_process_clients_know_the_content() {
    let net = start(NetConfig::default());
    let opener = net.0.virtual_opener();
    let profile = || GameProfile {
        id: Uuid::offline("Bob"),
        name: "Bob".into(),
        properties: Vec::new(),
    };
    let address = ([127, 0, 0, 1], 1).into();
    match virtual_client(&net, opener.open_remote(profile(), address)) {
        Cfg::Disconnect(d) => assert!(d.reason.plain().starts_with(REFUSAL)),
        other => panic!("a refusal expected, not {}", other.name()),
    }
    let packet = virtual_client(&net, opener.open(profile(), address));
    assert!(matches!(packet, Cfg::SelectKnownPacks(_)));
    // A client behind the embedding boundary is another program.
    let packet = virtual_client(&net, opener.open_embedded(profile(), address, false));
    assert!(matches!(packet, Cfg::Ping(_)));
    net.0.shutdown();
}
