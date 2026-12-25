//! A network with a small, fixed configuration and clients that reached the configuration phase.

use soulshale_net::{Arrivals, ConfigurationData, NetConfig, Network, StatusInfo};
use soulshale_protocol::client::{ClientError, TestClient};
use soulshale_protocol::packets::configuration::clientbound::{
    RegistryData, RegistryEntry, UpdateTags,
};
use soulshale_protocol::packets::handshake::Intent;
use soulshale_protocol::types::{Identifier, KnownPack};
use std::net::TcpStream;
use std::time::Duration;

pub type Client = TestClient<TcpStream>;

pub fn start(config: NetConfig) -> (Network, Arrivals) {
    let config = NetConfig {
        bind: ([127, 0, 0, 1], 0).into(),
        online_mode: false,
        compression_threshold: -1,
        brand: "Test".into(),
        channels: vec!["my:chan"],
        ..config
    };
    let registry = |data| RegistryData {
        registry: Identifier::vanilla("biome"),
        entries: vec![RegistryEntry {
            id: Identifier::vanilla("plains"),
            data,
        }],
    };
    let configuration = ConfigurationData::new(
        vec![KnownPack {
            namespace: "minecraft".into(),
            id: "core".into(),
            version: "1".into(),
        }],
        vec![Identifier::vanilla("vanilla")],
        &[registry(None)],
        &[registry(None)],
        &UpdateTags {
            registries: Vec::new(),
        },
    );
    Network::start(config, &StatusInfo::default(), configuration, None).expect("start")
}

/// A client of the server's version, logged in.
pub fn log_in((network, arrivals): &(Network, Arrivals)) -> Client {
    let stream = TcpStream::connect(network.local_addr()).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut client = TestClient::new(stream);
    client
        .handshake("localhost", 25565, Intent::Login)
        .expect("handshake");
    std::thread::scope(|scope| {
        let login = scope.spawn(|| client.login("Alice", None));
        arrivals.logins.recv().expect("login").admit(false);
        login.join().expect("thread").expect("login");
    });
    client
}

/// The server sent nothing more: its next packet does not come in time.
pub fn assert_silent(client: &mut Client) {
    let timeout = |c: &mut Client, d| c.stream_mut().set_read_timeout(Some(d)).expect("timeout");
    timeout(client, Duration::from_millis(200));
    match client.recv_raw() {
        Err(ClientError::Io(e)) => assert!(
            matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            "{e}"
        ),
        other => panic!("not silent: {other:?}"),
    }
    timeout(client, Duration::from_secs(10));
}
