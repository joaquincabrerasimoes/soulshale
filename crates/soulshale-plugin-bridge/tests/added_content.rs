//! A plugin adds blocks and items in its `load`, and the server installs them. Content is of the
//! whole process, so this is one test in a test binary of its own.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a test: a failed step fails it"
)]

use std::sync::{Mutex, PoisonError};

use soulshale_data::block::{BLOCK_COUNT, BlockId, STATE_COUNT, flags, property};
use soulshale_data::content;
use soulshale_data::item::{ITEMS, ItemId};
use soulshale_item::item_name::{block_description_id, description_id};
use soulshale_plugin::abi::structures::{mirror, rotation};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{AddedBlock, BlockState, Concurrent, ErrorCode, Key, block_type};
use soulshale_plugin_bridge::VanillaJar;
use soulshale_worldgen::template::transform::{Rotation, rotate_state};

const MANIFEST: &str = "id = \"tin\"\nname = \"tin\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"tin\"\nthreading = \"concurrent\"\n";

static ADDED: Mutex<Option<(AddedBlock, AddedBlock, u32)>> = Mutex::new(None);

struct Tin;

fn lamp(load: &mut Load<Tin, Concurrent>) -> Result<AddedBlock> {
    load.block("tin:lamp", "minecraft:redstone_lamp")
        .property("tier", ["low", "high"], "high")
        .property("lit", ["true", "false"], "false")
        .register()
}

impl ConcurrentPlugin for Tin {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        // What asks for tables of blocks before the content is there: they must not stay short.
        block_type(Key::of("minecraft:oak_planks")?)?;
        BlockState::parse("oak_log")?.transformed(rotation::CLOCKWISE_90, mirror::NONE)?;

        let ore = load
            .block("tin:ore", "minecraft:iron_ore")
            .hardness(4.5)
            .blast_resistance(7.0)
            .light(3)
            .register()?;
        let ingot = load
            .item("tin:ingot", "minecraft:iron_ingot")
            .max_stack_size(16)
            .register()?;
        let lamp = lamp(load)?;
        load.item("tin:lamp", "minecraft:redstone_lamp")
            .places("tin:lamp")
            .register()?;

        let code = |error: soulshale_plugin::Error| error.code();
        let twice = load.block("tin:ore", "minecraft:iron_ore").register();
        assert_eq!(twice.map_err(code), Err(ErrorCode::InvalidArgument));
        let unknown = load.item("tin:x", "minecraft:stone").places("tin:none");
        let unknown = unknown.register().expect_err("no such block");
        assert_eq!(unknown.code(), ErrorCode::InvalidArgument);
        assert!(unknown.to_string().contains("tin:none"), "{unknown}");
        // Known to the game only once every plugin is loaded.
        assert!(BlockState::parse("tin:ore").is_err());

        *ADDED.lock().unwrap_or_else(PoisonError::into_inner) = Some((ore, lamp, ingot));
        // What a plugin registered stays when its load fails.
        Err(soulshale_plugin::Error::new(ErrorCode::Other, "no tin"))
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Tin>>()
}

#[test]
fn a_plugin_adds_blocks_and_items() {
    let dir = std::env::temp_dir().join(format!("soulshale-content-{}", std::process::id()));
    let mut config = soulshale_config::Config::peek(&dir).expect("the defaults");
    config.server.plugins.enabled = false;
    let (host, ..) = soulshale_plugin_bridge::load(
        &dir,
        &config,
        soulshale_platform::time::now(),
        soulshale_game::effect::limits::AttributeLimits::default(),
        VanillaJar::None,
        || (),
    );
    let failed = host.load_linked(MANIFEST, entry);
    assert!(failed.is_err(), "its load fails");
    let added = ADDED.lock().unwrap_or_else(PoisonError::into_inner).take();
    let (ore, lamp, ingot) = added.expect("the plugin registered all");
    assert!(!content::is_settled());
    host.install_content().expect("installed");
    host.install_content().expect("once more does nothing");

    // The ids the plugin got are those of the game.
    let block = |name| BlockId::by_name(name).expect("a block");
    assert_eq!(ore.id as usize, BLOCK_COUNT);
    assert_eq!(ore.first_state.0 as usize, STATE_COUNT);
    assert_eq!(ingot as usize, ITEMS.len());
    assert_eq!(u32::from(block("tin:lamp").0), lamp.id);
    let default = block("tin:lamp").default_state();
    assert_eq!(u32::from(default.0), lamp.default_state.0);
    assert_eq!((ore.state_count, lamp.state_count), (1, 4));
    assert_eq!(default.get(property::LIT), Some(false));
    assert_eq!(default.value_by_name("tier"), Some("high"));

    let state = block("tin:ore").default_state();
    assert_eq!(state.misc().destroy_speed.to_bits(), 4.5f32.to_bits());
    assert_eq!(state.light_emission(), 3);
    assert!(state.has(flags::REQUIRES_CORRECT_TOOL), "as iron ore");
    let item = ItemId::by_name("tin:ingot").expect("an item");
    assert_eq!(item.info().max_stack_size, 16);
    let placed = ItemId::by_name("tin:lamp").and_then(ItemId::block);
    assert_eq!(placed, Some(block("tin:lamp")));

    // Language files name them in their own namespace.
    assert_eq!(block_description_id(block("tin:ore")), "block.tin.ore");
    assert_eq!(description_id(item.0), "item.tin.ingot");
    let lamp_item = ItemId::by_name("tin:lamp").expect("an item");
    assert_eq!(description_id(lamp_item.0), "block.tin.lamp");

    // The tables a plugin's load made too early hold for the added blocks.
    assert_eq!(soulshale_game::block::ignite_odds(state), 0);
    assert_eq!(rotate_state(state, Rotation::Clockwise90), state);
}
