//! Added blocks and items behind Vanilla's tables. Content is installed once per process, so
//! everything about installed content is one test.

use soulshale_data::block::{BLOCK_COUNT, BlockId, BlockState, STATE_COUNT, ids, property};
use soulshale_data::content::{
    BlockDef, Content, ContentError, ItemDef, PropertyDef, block_count, installed_block,
    installed_item, is_settled, item_count, state_count,
};
use soulshale_data::item::{ITEMS, ItemId};
use soulshale_data::registry;

fn prop(name: &str, values: &[&str], default: &str) -> PropertyDef {
    PropertyDef {
        name: name.into(),
        values: values.iter().map(|&v| v.into()).collect(),
        default: default.into(),
    }
}

#[test]
fn refuses_bad_content() {
    let stone = ids::STONE.default_state();
    let mut c = Content::new();
    let err = |c: &mut Content, def: BlockDef| c.block(&def).unwrap_err();
    for name in ["tin", "Mod:tin", "mod:t in", ""] {
        let e = err(&mut c, BlockDef::new(name, stone));
        assert_eq!(e, ContentError::InvalidName(name.into()));
    }
    let e = err(&mut c, BlockDef::new("minecraft:stone", stone));
    assert_eq!(e, ContentError::Duplicate("minecraft:stone".into()));

    let with = |p: Vec<PropertyDef>| BlockDef {
        properties: p,
        ..BlockDef::new("mod:a", stone)
    };
    for bad in [
        vec![prop("x", &[], "")],
        vec![prop("x", &["a", "a"], "a")],
        vec![prop("X", &["a"], "a")],
        vec![prop("x", &["a"], "a"), prop("x", &["b"], "b")],
    ] {
        let e = err(&mut c, with(bad));
        assert!(matches!(e, ContentError::InvalidProperty { .. }), "{e}");
    }
    let e = err(&mut c, with(vec![prop("x", &["a"], "b")]));
    assert!(matches!(e, ContentError::InvalidDefault { .. }), "{e}");

    // More states than ids are left: refused, and the name stays free.
    let digits: Vec<String> = (0..256).map(|i| i.to_string()).collect();
    let digits: Vec<&str> = digits.iter().map(String::as_str).collect();
    let e = err(
        &mut c,
        with(vec![prop("x", &digits, "0"), prop("y", &digits, "0")]),
    );
    assert_eq!(e, ContentError::TooMany("block states"));
    assert!(c.block(&BlockDef::new("mod:a", stone)).is_ok());
    let e = err(&mut c, BlockDef::new("mod:a", stone));
    assert_eq!(e, ContentError::Duplicate("mod:a".into()));
}

#[test]
fn added_content_reads_like_vanillas() {
    let vanilla_states: Vec<_> = (0..STATE_COUNT)
        .map(|i| BlockState(u16::try_from(i).unwrap()))
        .map(|s| (s.block(), s.flags(), s.light_emission()))
        .collect();

    let mut c = Content::new();
    let ore = c
        .block(&BlockDef {
            hardness: Some(4.5),
            light_emission: Some(7),
            ..BlockDef::new("mod:tin_ore", ids::STONE.default_state())
        })
        .unwrap();
    let machine = c
        .block(&BlockDef {
            // Out of order on purpose: states are laid out by property name.
            properties: vec![
                prop("tier", &["basic", "elite", "ultimate"], "elite"),
                prop("lit", &["true", "false"], "false"),
            ],
            ..BlockDef::new("mod:machine", ids::FURNACE.default_state())
        })
        .unwrap();
    let ore_item = c
        .item(&ItemDef {
            block: Some(ore),
            max_stack_size: Some(16),
            ..ItemDef::new("mod:tin_ore", ItemId::by_name("minecraft:stone").unwrap())
        })
        .unwrap();
    assert_eq!(c.block_id("mod:machine"), Some(machine));
    let (first, count, default) = c.states_of(machine).unwrap();
    assert!(!is_settled());
    c.install().unwrap();
    assert!(is_settled());
    assert_eq!((first.0, count), (machine.info().first_state, 6));
    assert_eq!(default, machine.default_state());
    assert_eq!(
        Content::new().install().unwrap_err(),
        ContentError::AlreadyInstalled
    );

    // What is asked for again exactly as it was added is found, anything else is not.
    let ore_def = BlockDef {
        hardness: Some(4.5),
        light_emission: Some(7),
        ..BlockDef::new("mod:tin_ore", ids::STONE.default_state())
    };
    assert_eq!(installed_block(&ore_def), Some(ore));
    let harder = BlockDef {
        hardness: Some(5.0),
        ..ore_def
    };
    assert_eq!(installed_block(&harder), None);
    let plain = ItemDef::new("mod:tin_ore", ItemId::by_name("minecraft:stone").unwrap());
    assert_eq!(installed_item(&plain), None);
    let placing = ItemDef {
        block: Some(ore),
        max_stack_size: Some(16),
        ..plain
    };
    assert_eq!(installed_item(&placing), Some(ore_item));

    // Ids follow Vanilla's.
    assert_eq!(usize::from(ore.0), BLOCK_COUNT);
    assert_eq!(usize::from(ore_item.0), ITEMS.len());
    assert_eq!(block_count(), BLOCK_COUNT + 2);
    assert_eq!(state_count(), STATE_COUNT + 1 + 6);
    assert_eq!(item_count(), ITEMS.len() + 1);

    // Names both ways, through the registries too.
    assert_eq!(BlockId::by_name("mod:tin_ore"), Some(ore));
    assert_eq!(ItemId::by_name("mod:tin_ore"), Some(ore_item));
    assert_eq!(registry::BLOCK.name(machine.0), Some("mod:machine"));
    assert_eq!(registry::BLOCK.len(), BLOCK_COUNT + 2);
    assert_eq!(registry::ENTITY_TYPE.id("mod:tin_ore"), None);
    assert_eq!(BlockId::by_name("mod:none"), None);

    // Facts: the template's, with the changes.
    let s = ore.default_state();
    assert!(s.is_valid());
    assert_eq!(s.block(), ore);
    assert_eq!(s.misc().destroy_speed.to_bits(), 4.5f32.to_bits());
    assert_eq!(s.light_emission(), 7);
    let stone = ids::STONE.default_state();
    assert_eq!(s.light_dampening(), stone.light_dampening());
    assert_eq!(s.collision_shape(), stone.collision_shape());
    assert_eq!(s.flags(), stone.flags());
    assert_eq!(ore_item.block(), Some(ore));
    assert_eq!(ore.info().item, ore_item.0);
    assert_eq!(ore_item.info().max_stack_size, 16);

    // Properties: Vanilla's typed handle and names of its own.
    let s = machine.default_state();
    assert_eq!(s.value_by_name("tier"), Some("elite"));
    assert_eq!(s.get(property::LIT), Some(false));
    let lit = s.with(property::LIT, true).unwrap();
    assert_eq!(lit.value_by_name("lit"), Some("true"));
    assert_eq!(lit.value_by_name("tier"), Some("elite"));
    let top = lit.with_by_name("tier", "ultimate").unwrap();
    assert_eq!(top.get(property::LIT), Some(true));
    assert_eq!(
        top.properties().collect::<Vec<_>>(),
        [("lit", "true"), ("tier", "ultimate")]
    );
    assert_eq!(top.with_by_name("tier", "none"), None);
    let mut seen = std::collections::HashSet::new();
    for i in 0..machine.info().state_count {
        let s = BlockState(machine.info().first_state + i);
        assert_eq!(s.block(), machine);
        assert!(seen.insert(s.properties().collect::<Vec<_>>()));
    }

    // An id nobody has is invalid; Vanilla's entries are untouched.
    assert!(!BlockState(u16::try_from(state_count()).unwrap()).is_valid());
    for (i, before) in vanilla_states.iter().enumerate() {
        let s = BlockState(u16::try_from(i).unwrap());
        assert_eq!((s.block(), s.flags(), s.light_emission()), *before);
    }
}
