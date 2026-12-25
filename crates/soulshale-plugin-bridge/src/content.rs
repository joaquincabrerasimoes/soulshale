//! `register_block` and `register_item` of `soulshale.data`: the plugins' blocks and items on
//! their way into the game's tables ([`soulshale_data::content`]).

use std::sync::PoisonError;

use soulshale_abi::data::{
    AddedBlock, BlockProperty, BlockRegistration, ItemRegistration, block_field,
    registration_limits,
};
use soulshale_abi::{Str, status};
use soulshale_data::block::{BLOCK_COUNT, BlockId, BlockState};
use soulshale_data::content::{self, BlockDef, Content, ContentError, ItemDef, PropertyDef};
use soulshale_data::item::{ITEMS, ItemId};
use soulshale_plugin_host::ContentRegistry;
use soulshale_plugin_host::api::{Error, Result};
use soulshale_plugin_host::lockcheck::CheckedMutex;

use super::{field_items, field_str, parse_state};

/// What the plugins of one server register while they load, in that order; `None` once it is
/// installed.
pub(crate) struct Registrations(CheckedMutex<Option<Content>>);

impl Registrations {
    pub(crate) fn new() -> Self {
        Self(CheckedMutex::new("content", Some(Content::new())))
    }

    /// Runs `add` with the content, or `installed` when the blocks and items are fixed already: by
    /// this server, or by an earlier one of the process.
    fn add<R>(
        &self,
        name: &str,
        add: impl FnOnce(&mut Content) -> Result<R>,
        installed: impl FnOnce() -> Option<R>,
    ) -> Result<R> {
        let mut content = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match content.as_mut().filter(|_| !content::is_settled()) {
            Some(content) => add(content),
            None => installed().ok_or_else(|| {
                Error::new(
                    status::WRONG_PHASE,
                    format!(
                        "{name} cannot be added now: blocks and items are fixed when the first \
                         server of the process has loaded its plugins, and there is none exactly \
                         like it"
                    ),
                )
            }),
        }
    }
}

fn refused(error: &ContentError) -> Error {
    let code = match error {
        ContentError::TooMany(_) => status::LIMIT,
        ContentError::AlreadyInstalled => status::WRONG_PHASE,
        ContentError::InvalidName(_)
        | ContentError::Duplicate(_)
        | ContentError::InvalidProperty { .. }
        | ContentError::InvalidDefault { .. } => status::INVALID_ARGUMENT,
    };
    Error::new(code, error.to_string())
}

/// A name in the record of the current call, of a length worth keeping.
fn name<R>(record: &R, text: Str) -> Result<&str> {
    let max = registration_limits::MAX_NAME;
    let name = field_str(record, text)?;
    if name.len() > max as usize {
        return Err(Error::new(
            status::LIMIT,
            format!("a name is longer than {max} bytes"),
        ));
    }
    Ok(name)
}

fn property(property: &BlockProperty) -> Result<PropertyDef> {
    let values = field_items(property, property.values);
    if values.len() > usize::from(u16::MAX) {
        return Err(Error::new(status::LIMIT, "a property has too many values"));
    }
    Ok(PropertyDef {
        name: name(property, property.name)?.to_owned(),
        values: values
            .iter()
            .map(|&value| name(property, value).map(str::to_owned))
            .collect::<Result<_>>()?,
        default: name(property, property.default_value)?.to_owned(),
    })
}

fn block_def(spec: &BlockRegistration) -> Result<BlockDef> {
    if (spec.size as usize) < size_of::<BlockRegistration>() {
        return Err(Error::invalid("the record is too short"));
    }
    let block = name(spec, spec.name)?;
    let invalid = |what: &str| Err(Error::invalid(format!("{block}: {what}")));
    let like = field_str(spec, spec.like)?;
    // An added block may differ from start to start, Vanilla's do not.
    let Some(like) = parse_state(like).filter(|s| usize::from(s.block().0) < BLOCK_COUNT) else {
        return invalid(&format!(
            "{like:?} is no block of Vanilla or a state of one"
        ));
    };
    let has = |field: u32| spec.fields & field != 0;
    let known = block_field::HARDNESS | block_field::BLAST_RESISTANCE | block_field::LIGHT_EMISSION;
    if spec.fields & !known != 0 {
        return invalid("a field is set that this server does not know");
    }
    let hardness = has(block_field::HARDNESS).then_some(spec.hardness);
    if hardness.is_some_and(|h| !h.is_finite() || (h < 0.0 && h.to_bits() != (-1f32).to_bits())) {
        return invalid("the hardness is a finite number of at least 0, or -1");
    }
    let blast_resistance = has(block_field::BLAST_RESISTANCE).then_some(spec.blast_resistance);
    if blast_resistance.is_some_and(|r| !r.is_finite() || r < 0.0) {
        return invalid("the blast resistance is a finite number of at least 0");
    }
    let light_emission = match has(block_field::LIGHT_EMISSION).then_some(spec.light_emission) {
        None => None,
        Some(light) => match u8::try_from(light).ok().filter(|&l| l <= 15) {
            None => return invalid("the light is a number from 0 to 15"),
            light => light,
        },
    };
    let properties = field_items(spec, spec.properties);
    if properties.len() > registration_limits::MAX_PROPERTIES as usize {
        return Err(Error::new(
            status::LIMIT,
            format!("{block} has too many properties"),
        ));
    }
    Ok(BlockDef {
        name: block.to_owned(),
        properties: properties.iter().map(property).collect::<Result<_>>()?,
        like,
        hardness,
        blast_resistance,
        light_emission,
    })
}

/// The definition of an item, whose block `block_id` finds.
fn item_def(
    spec: &ItemRegistration,
    block_id: impl FnOnce(&str) -> Option<BlockId>,
) -> Result<ItemDef> {
    let item = name(spec, spec.name)?;
    let invalid = |what: &str| Err(Error::invalid(format!("{item}: {what}")));
    let like = field_str(spec, spec.like)?;
    let Some(like) = ItemId::by_name(like).filter(|i| usize::from(i.0) < ITEMS.len()) else {
        return invalid(&format!("{like:?} is no item of Vanilla"));
    };
    let block = match field_str(spec, spec.block)? {
        "" => None,
        block => match block_id(block) {
            None => return invalid(&format!("there is no block {block:?} to place")),
            block => block,
        },
    };
    let max = registration_limits::MAX_STACK_SIZE;
    let max_stack_size = match spec.max_stack_size {
        0 => None,
        size => match u8::try_from(size).ok().filter(|&s| u32::from(s) <= max) {
            None => return invalid(&format!("the largest stack is a number up to {max}")),
            size => size,
        },
    };
    Ok(ItemDef {
        name: item.to_owned(),
        like,
        block,
        max_stack_size,
    })
}

fn added_block(id: BlockId, (first, count, default): (BlockState, u16, BlockState)) -> AddedBlock {
    AddedBlock {
        size: soulshale_abi::size_of::<AddedBlock>(),
        id: u32::from(id.0),
        first_state: u32::from(first.0),
        state_count: u32::from(count),
        default_state: u32::from(default.0),
    }
}

impl ContentRegistry for Registrations {
    fn register_block(&self, spec: &BlockRegistration) -> Result<AddedBlock> {
        let def = block_def(spec)?;
        self.add(
            &def.name,
            |content| {
                let id = content.block(&def).map_err(|e| refused(&e))?;
                let states = content.states_of(id);
                let states = states.ok_or_else(|| Error::code(status::ERROR))?;
                Ok(added_block(id, states))
            },
            || {
                let id = content::installed_block(&def)?;
                let info = id.info();
                let first = BlockState(info.first_state);
                Some(added_block(
                    id,
                    (first, info.state_count, id.default_state()),
                ))
            },
        )
    }

    fn register_item(&self, spec: &ItemRegistration) -> Result<u32> {
        if (spec.size as usize) < size_of::<ItemRegistration>() {
            return Err(Error::invalid("the record is too short"));
        }
        self.add(
            name(spec, spec.name)?,
            |content| {
                let find =
                    |block: &str| content.block_id(block).or_else(|| BlockId::by_name(block));
                let def = item_def(spec, find)?;
                content.item(&def).map_err(|e| refused(&e))
            },
            || content::installed_item(&item_def(spec, BlockId::by_name).ok()?),
        )
        .map(|id| u32::from(id.0))
    }

    fn install(&self) -> std::result::Result<(), String> {
        let mut content = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(content) = content.take() else {
            return Ok(());
        };
        if content.is_empty() {
            content::settle();
            return Ok(());
        }
        content.install().map_err(|_| {
            "another server in this process started while the plugins loaded, so the blocks and \
             items they add cannot be installed; start this server first or in a process of its own"
                .to_owned()
        })?;
        log::info!(
            "Plugins added {} blocks and {} items",
            content::block_count() - BLOCK_COUNT,
            content::item_count() - ITEMS.len()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use soulshale_abi::{Items, size_of as record_size};

    use super::*;

    fn block(name: &'static str, like: &'static str) -> BlockRegistration {
        BlockRegistration {
            size: record_size::<BlockRegistration>(),
            fields: 0,
            name: Str::new(name),
            like: Str::new(like),
            properties: Items::new(&[]),
            hardness: 0.0,
            blast_resistance: 0.0,
            light_emission: 0,
        }
    }

    fn item(name: &'static str, block: &'static str) -> ItemRegistration {
        ItemRegistration {
            size: record_size::<ItemRegistration>(),
            max_stack_size: 0,
            name: Str::new(name),
            like: Str::new("minecraft:stone"),
            block: Str::new(block),
        }
    }

    /// Installs nothing: the other tests of this process need Vanilla's tables.
    #[test]
    fn what_a_plugin_gets_wrong_is_refused_with_its_reason() {
        let registry = Registrations::new();
        let refused = |spec: &BlockRegistration| {
            let error = registry.register_block(spec).expect_err("refused");
            (error.code, error.message().to_owned())
        };
        let good = block("test:a", "minecraft:stone");
        let with = |fields, hardness, light_emission| BlockRegistration {
            fields,
            hardness,
            blast_resistance: hardness,
            light_emission,
            ..good
        };
        for (spec, reason) in [
            (block("a", "stone"), "identifier"),
            (block("minecraft:stone", "stone"), "registered already"),
            (block("test:a", "test:b"), "no block of Vanilla"),
            (block("test:a", "furnace[lit=x]"), "no block of Vanilla"),
            (with(block_field::HARDNESS, f32::NAN, 0), "hardness"),
            (with(block_field::HARDNESS, -0.5, 0), "hardness"),
            (with(block_field::BLAST_RESISTANCE, -1.0, 0), "blast"),
            (with(block_field::LIGHT_EMISSION, 0.0, 16), "light"),
            (with(1 << 31, 0.0, 0), "does not know"),
            (BlockRegistration { size: 8, ..good }, "too short"),
        ] {
            let (code, message) = refused(&spec);
            assert_eq!(code, status::INVALID_ARGUMENT, "{message}");
            assert!(message.contains(reason), "{message:?} names {reason:?}");
        }
        let long: &'static str = String::leak(format!("test:{}", "a".repeat(300)));
        assert_eq!(refused(&block(long, "stone")).0, status::LIMIT);

        // Nothing of that was kept, and the ids follow each other.
        let first = registry.register_block(&good).expect("a block");
        assert_eq!(first.id as usize, BLOCK_COUNT);
        let values = [Str::new("true"), Str::new("false")];
        let lit = [BlockProperty {
            name: Str::new("lit"),
            values: Items::new(&values),
            default_value: Str::new("false"),
        }];
        let lamp = BlockRegistration {
            properties: Items::new(&lit),
            ..block("test:lamp", "minecraft:redstone_lamp")
        };
        let lamp = registry.register_block(&lamp).expect("a lamp");
        assert_eq!(lamp.id, first.id + 1);
        assert_eq!(lamp.first_state, first.first_state + 1);
        assert_eq!(lamp.state_count, 2);
        assert_eq!(lamp.default_state, lamp.first_state + 1);

        let error = registry.register_item(&item("test:x", "test:none"));
        let error = error.expect_err("an unknown block");
        assert!(error.message().contains("test:none"), "{}", error.message());
        let large = ItemRegistration {
            max_stack_size: 100,
            ..item("test:x", "")
        };
        assert!(registry.register_item(&large).is_err());
        let id = registry.register_item(&item("test:lamp", "test:lamp"));
        assert_eq!(id.ok(), u32::try_from(ITEMS.len()).ok());
    }
}
