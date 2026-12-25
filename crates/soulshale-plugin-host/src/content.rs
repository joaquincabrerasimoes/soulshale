//! Blocks and items the plugins add (`soulshale.data` 1.14 `register_block`, `register_item`).
//! The server keeps them ([`ContentRegistry`]); the host says who may add some and when: every
//! plugin in its `load`, and once all are loaded the server installs what came together
//! ([`PluginHost::install_content`]).
//!
//! Nothing is taken back when a plugin fails or is turned off. The ids are given out already, and
//! a world whose blocks are gone does not open any more.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use soulshale_abi::data::{AddedBlock, BlockRegistration, ItemRegistration};
use soulshale_abi::status;

use crate::api::{Error, Result};
use crate::{Inner, Plugin, PluginHost};

/// The server's side of the added blocks and items.
pub trait ContentRegistry: Send + Sync {
    /// Adds a block. `WRONG_PHASE` once the blocks are fixed, unless exactly this one is there.
    fn register_block(&self, spec: &BlockRegistration) -> Result<AddedBlock>;
    /// Adds an item and returns its id, with the errors of [`Self::register_block`].
    fn register_item(&self, spec: &ItemRegistration) -> Result<u32>;
    /// Fixes the blocks and items and puts what was registered into the game, once; the error is
    /// for the log.
    fn install(&self) -> std::result::Result<(), String>;
}

/// Where the plugins' blocks and items go ([`Settings::content`](crate::Settings::content)).
#[derive(Clone)]
pub struct ContentRegistryRef(pub Arc<dyn ContentRegistry>);

impl std::fmt::Debug for ContentRegistryRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ContentRegistryRef")
    }
}

impl Inner {
    /// Registers a block or an item of `plugin` with `register`.
    pub(crate) fn add_content<R>(
        &self,
        plugin: &Plugin,
        register: impl FnOnce(&dyn ContentRegistry) -> Result<R>,
    ) -> Result<R> {
        if !self.may_register(plugin) {
            return Err(Error::new(
                status::WRONG_PHASE,
                "blocks and items are registered in load",
            ));
        }
        let Some(registry) = &self.settings.content else {
            return Err(Error::new(
                status::UNSUPPORTED,
                "this server takes no blocks and items",
            ));
        };
        let result = register(&*registry.0);
        match &result {
            Ok(_) => {
                plugin.added_content.fetch_add(1, Ordering::Relaxed);
            }
            // A plugin that is turned on while the server runs gets its blocks at the next start.
            Err(e) if e.code == status::WRONG_PHASE => self.only_at_start(plugin, "new block")?,
            Err(_) => {}
        }
        result
    }
}

impl Plugin {
    /// Says that what the plugin, whose `load` failed, had registered stays.
    pub(crate) fn note_kept_content(&self) {
        let added = self.added_content.load(Ordering::Relaxed);
        if added > 0 {
            log::warn!(
                "Plugin {}: the {added} blocks and items it registered before its load failed \
                 stay in the game, so that worlds keep them",
                self.id()
            );
        }
    }
}

impl PluginHost {
    /// Puts the blocks and items the plugins registered into the game. The server calls it once,
    /// when all plugins are loaded and before it builds a table of blocks or items.
    pub fn install_content(&self) -> std::result::Result<(), String> {
        match &self.inner.settings.content {
            Some(registry) => registry.0.install(),
            None => Ok(()),
        }
    }
}
