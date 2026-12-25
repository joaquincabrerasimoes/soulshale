//! Without added content, every byte of the configuration phase is what Vanilla clients always
//! got. Content is installed once per process, so this is a test file of its own.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may unwrap, panic, index and do unchecked arithmetic on the values they build"
)]

mod common;

use soulshale_net::NetConfig;
use soulshale_protocol::Packet;
use soulshale_protocol::packets::configuration::{clientbound as ccb, serverbound as csb};
use soulshale_protocol::types::KnownPack;

/// A packet body: the id, then `fields`.
fn body(id: i32, fields: &[u8]) -> Vec<u8> {
    let mut out = vec![u8::try_from(id).expect("one byte")];
    out.extend_from_slice(fields);
    out
}

#[test]
fn a_plain_client_gets_the_same_bytes_as_ever() {
    let net = common::start(NetConfig::default());
    let mut client = common::log_in(&net);
    for expected in [
        body(ccb::CustomPayload::ID, b"\x0fminecraft:brand\x04Test"),
        body(ccb::CustomPayload::ID, b"\x12minecraft:registermy:chan"),
        body(ccb::UpdateEnabledFeatures::ID, b"\x01\x11minecraft:vanilla"),
        body(ccb::SelectKnownPacks::ID, b"\x01\x09minecraft\x04core\x011"),
    ] {
        assert_eq!(client.recv_raw().expect("packet"), expected);
    }
    // A pong nobody asked for changes nothing.
    client.send(&csb::Pong { id: 0 }).expect("send");
    common::assert_silent(&mut client);
    client
        .send(&csb::SelectKnownPacks {
            packs: vec![KnownPack {
                namespace: "minecraft".into(),
                id: "core".into(),
                version: "1".into(),
            }],
        })
        .expect("send");
    for expected in [
        body(
            ccb::RegistryData::ID,
            b"\x0fminecraft:biome\x01\x10minecraft:plains\x00",
        ),
        body(ccb::UpdateTags::ID, b"\x00"),
        body(ccb::FinishConfiguration::ID, b""),
    ] {
        assert_eq!(client.recv_raw().expect("packet"), expected);
    }
    client.send(&csb::FinishConfiguration).expect("send");
    assert_eq!(net.1.joins.recv().expect("joined").profile.name, "Alice");
    net.0.shutdown();
}
