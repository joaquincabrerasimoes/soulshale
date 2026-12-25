//! Blocks and items of the plugin's own: a block of tin and a lamp, each with the item that places
//! it. What they drop and which tool breaks them is in the data pack of the package
//! (`pack.mcmeta`, `data/`).
//!
//! Clients need a mod with the same blocks to show them.

#![forbid(unsafe_code)]

use soulshale_plugin::prelude::*;

struct Blocks;

impl Plugin for Blocks {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        // Always in this order: worlds are saved with the ids.
        load.block("rustytest:tin_block", "minecraft:iron_block")
            .register()?;
        load.item("rustytest:tin_block", "minecraft:iron_block")
            .places("rustytest:tin_block")
            .register()?;

        // `like` gives the looks and sounds, not the behaviour: redstone does not switch it.
        load.block("rustytest:lamp", "minecraft:redstone_lamp")
            .property("lit", ["true", "false"], "false")
            .register()?;
        load.item("rustytest:lamp", "minecraft:redstone_lamp")
            .places("rustytest:lamp")
            .register()?;
        Ok(Self)
    }
}

soulshale_plugin::export_plugin!(Blocks);
