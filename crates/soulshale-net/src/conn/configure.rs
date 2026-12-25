//! The configuration phase: its tasks in Vanilla's order, from the brand to
//! `finish_configuration` (`ServerConfigurationPacketListenerImpl`).

use super::neoforge;
use super::resource_pack::{Ready, in_time};
use super::{Conn, Error, Result, unexpected_query};
use soulshale_protocol::State;
use soulshale_protocol::packets::common::ClientInfo;
use soulshale_protocol::packets::configuration as cfg;
use soulshale_protocol::sets::ServerboundConfiguration;
use soulshale_protocol::types::{GameProfile, Identifier, RawBytes};

/// The configuration task waited for, in Vanilla's order after the server's own content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Task {
    /// The client is ready for the ids of added content ([`neoforge`]).
    ContentReady,
    /// The client's answer to the ids of added content.
    ContentSync,
    /// `SynchronizeRegistriesTask`: the answer to `select_known_packs`.
    KnownPacks,
    /// `ServerCodeOfConductConfigurationTask`.
    CodeOfConduct,
    /// The plugins offer the player resource packs.
    Offers,
    /// `ServerResourcePackConfigurationTask`.
    ResourcePack,
    /// Plugins keep the client in configuration (Paper's configuration tasks).
    Plugins,
    /// `JoinWorldTask`: the client's `finish_configuration`.
    Join,
}

impl Conn {
    /// The configuration phase; `info`: what the client sent before. `again`: the world sent
    /// the player back (`switchToConfig`); like Vanilla's `returnToWorld`, only the
    /// plugins' holds run then, the client keeps what it was sent before.
    pub(super) async fn configure(
        &mut self,
        profile: &GameProfile,
        mut info: Option<ClientInfo>,
        again: bool,
    ) -> Result<ClientInfo> {
        self.enter(
            State::Configuration,
            Some(self.shared.config.configuration_timeout),
        );
        let data = self.shared.configuration();
        let mut task = if again {
            self.next_task(Task::ResourcePack, profile, info.as_ref())
        } else {
            self.start_configuration(&data)?
        };
        loop {
            let Some(packet) = self
                .recv_or_released(ServerboundConfiguration::decode, None)
                .await?
            else {
                task = match (task, self.packs.ready.take()) {
                    (Task::Offers, Some(Ready::Offers(offers))) => {
                        let offers = in_time(offers, profile);
                        self.resource_packs(offers, profile, info.as_ref())
                    }
                    (Task::ResourcePack, Some(Ready::Overdue)) => {
                        self.packs_overdue()?;
                        self.next_task(task, profile, info.as_ref())
                    }
                    (Task::Plugins, _) if self.holds.is_free() => self.finish_configuration(),
                    _ => task,
                };
                continue;
            };
            self.rate(packet.cost())?;
            match packet {
                ServerboundConfiguration::ClientInformation(c) => info = Some(c.0),
                ServerboundConfiguration::SelectKnownPacks(p) if task == Task::KnownPacks => {
                    let registries = if p.packs == data.offered_packs {
                        &data.registries_known
                    } else {
                        &data.registries_full
                    };
                    for r in registries {
                        self.out.send_shared(r);
                    }
                    self.out.send_shared(&data.tags);
                    task = self.next_task(task, profile, info.as_ref());
                }
                ServerboundConfiguration::AcceptCodeOfConduct(_) if task == Task::CodeOfConduct => {
                    task = self.next_task(task, profile, info.as_ref());
                }
                ServerboundConfiguration::ResourcePack(p) => {
                    if self.configuration_pack_answer(p.id, p.action)? && task == Task::ResourcePack
                    {
                        task = self.next_task(task, profile, info.as_ref());
                    }
                }
                ServerboundConfiguration::FinishConfiguration(_) if task == Task::Join => {
                    self.holds.close();
                    return Ok(info.unwrap_or_default());
                }
                ServerboundConfiguration::KeepAlive(k) => self.keepalive_answer(k.id)?,
                ServerboundConfiguration::CustomPayload(p)
                    if task == Task::ContentSync
                        && p.channel.as_str() == neoforge::SYNC_COMPLETED =>
                {
                    task = self.offer_known_packs(&data);
                }
                ServerboundConfiguration::CustomPayload(p) => {
                    if p.channel.as_str() == "minecraft:brand"
                        && let Ok(brand) =
                            soulshale_protocol::codec::Reader::new(&p.data.0).string(128)
                    {
                        self.details.set_brand(brand);
                    } else if p.channel.as_str() == soulshale_protocol::packets::common::MOD_LIST {
                        self.details.append_mods(&p.data.0)?;
                    }
                }
                // `handleCookieResponse`: the server never asks for cookies.
                ServerboundConfiguration::CookieResponse(_) => return Err(unexpected_query()),
                ServerboundConfiguration::Pong(p) => task = self.content_pong(p.id, task)?,
                ServerboundConfiguration::CustomClickAction(_) => {}
                ServerboundConfiguration::SelectKnownPacks(_)
                | ServerboundConfiguration::AcceptCodeOfConduct(_)
                | ServerboundConfiguration::FinishConfiguration(_) => {
                    return Err(Error::Invalid("unexpected configuration packet").into());
                }
            }
        }
    }

    /// `startConfiguration`: the brand, channels, links, features and the known packs; the
    /// task queue starts with the answer to the packs. With added content the client gets its
    /// ids before the known packs, or is refused.
    fn start_configuration(&self, data: &crate::ConfigurationData) -> Result<Task> {
        let sync_content = self.syncs_content()?;
        let mut brand = Vec::new();
        soulshale_protocol::codec::write_str(&mut brand, &self.shared.config.brand);
        self.out.send(&cfg::clientbound::CustomPayload {
            channel: Identifier::vanilla("brand"),
            data: RawBytes(brand),
        });
        let config = &self.shared.config;
        if !config.channels.is_empty() {
            self.out.send(&cfg::clientbound::CustomPayload {
                channel: Identifier::vanilla("register"),
                data: RawBytes(config.channels.join("\0").into_bytes()),
            });
        }
        if !config.server_links.is_empty() {
            self.out.send(&cfg::clientbound::ServerLinks {
                links: config.server_links.clone(),
            });
        }
        self.out.send_shared(&data.features);
        Ok(if sync_content {
            self.announce_content()
        } else {
            self.offer_known_packs(data)
        })
    }

    /// `SynchronizeRegistriesTask.start`.
    fn offer_known_packs(&self, data: &crate::ConfigurationData) -> Task {
        self.out.send_shared(&data.select_known_packs);
        Task::KnownPacks
    }

    /// Starts the configuration task after `done` and returns it: the code of conduct, the
    /// resource packs, then joining (`finish_configuration`).
    fn next_task(&mut self, done: Task, profile: &GameProfile, info: Option<&ClientInfo>) -> Task {
        let locale = info.map(|i| i.language.as_str());
        let config = &self.shared.config;
        // Clients of the multi-version layer older than 1.21.9 cannot show (or accept) it.
        let shows_conduct = self
            .adapter
            .as_ref()
            .is_none_or(|a| a.version().has_code_of_conduct());
        if done < Task::CodeOfConduct && !config.code_of_conduct.is_empty() && shows_conduct {
            let text = config
                .code_of_conduct
                .get(&locale.unwrap_or("en_us").to_lowercase())
                .or_else(|| config.code_of_conduct.get("en_us"))
                .or_else(|| config.code_of_conduct.values().next())
                .cloned()
                .unwrap_or_default();
            self.out.send(&cfg::clientbound::CodeOfConduct { text });
            return Task::CodeOfConduct;
        }
        if done < Task::Offers {
            if self.ask_plugins(profile, locale) {
                return Task::Offers;
            }
            return self.resource_packs(Vec::new(), profile, info);
        }
        if !self.holds.is_free() {
            return Task::Plugins;
        }
        self.finish_configuration()
    }

    /// Sends the resource packs, the plugins' `offers` among them; the task to wait for.
    fn resource_packs(
        &mut self,
        offers: Vec<crate::ResourcePackInfo>,
        profile: &GameProfile,
        info: Option<&ClientInfo>,
    ) -> Task {
        if self.send_resource_packs(offers) {
            Task::ResourcePack
        } else {
            self.next_task(Task::ResourcePack, profile, info)
        }
    }

    /// Sends `finish_configuration`: the client joins once it answers.
    fn finish_configuration(&mut self) -> Task {
        self.holds.close();
        self.out.send(&cfg::clientbound::FinishConfiguration);
        // The client is in play after `finish_configuration`: a configuration keepalive sent
        // now would reach it as an unknown play packet.
        self.keepalive.enabled = false;
        Task::Join
    }
}
