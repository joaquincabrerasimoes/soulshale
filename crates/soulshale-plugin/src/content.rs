//! Blocks and items the plugin adds to the game: [`Load::block`](crate::Load::block) and
//! [`Load::item`](crate::Load::item).

use std::marker::PhantomData;

use soulshale_abi::data::{BlockProperty, BlockRegistration, ItemRegistration, block_field};
use soulshale_abi::{self as abi, Items, Str};

use crate::error::Result;
use crate::load::Load;
use crate::raw;
use crate::world::BlockState;

impl<P, M> Load<P, M> {
    /// Adds a block to the game (`myplugin:tin_block`). It is like a Vanilla block, or like one
    /// state of it (`minecraft:furnace[lit=true]`): it has its shapes, sounds, light, map colour,
    /// piston reaction and tool rule, but not its properties, block entity, tags or drops. Tags and
    /// the loot table come from a data pack, best in the plugin's own package. What the Vanilla
    /// block does by itself, such as a lamp that redstone switches, the plugin does in its event
    /// handlers.
    ///
    /// Register the same blocks and items in the same order at every start: worlds are saved with
    /// their ids. A new version may add more after them. A server refuses to open a world whose
    /// blocks are gone or changed their properties or order; an Anvil world opens, and blocks that
    /// are gone turn into air.
    ///
    /// Clients have to know the block too: a client without a mod for it cannot show it.
    ///
    /// ```no_run
    /// # use soulshale_plugin::prelude::*;
    /// # struct Tin;
    /// # impl Plugin for Tin {
    /// fn load(load: &mut Load<Self>) -> Result<Self> {
    ///     load.block("tin:tin_block", "minecraft:iron_block")
    ///         .hardness(4.0)
    ///         .register()?;
    ///     load.item("tin:tin_block", "minecraft:iron_block")
    ///         .places("tin:tin_block")
    ///         .register()?;
    ///     let lamp = load
    ///         .block("tin:lamp", "minecraft:redstone_lamp")
    ///         .property("lit", ["true", "false"], "false")
    ///         .register()?;
    ///     assert_eq!(lamp.state_count, 2);
    ///     load.item("tin:tin_ingot", "minecraft:iron_ingot").register()?;
    ///     Ok(Self)
    /// }
    /// # }
    /// ```
    pub fn block(&mut self, name: impl Into<String>, like: impl Into<String>) -> NewBlock<'_> {
        NewBlock {
            name: name.into(),
            like: like.into(),
            properties: Vec::new(),
            hardness: None,
            blast_resistance: None,
            light: None,
            _load: PhantomData,
        }
    }

    /// Adds an item to the game (`myplugin:tin_ingot`), like a Vanilla item: it has its default
    /// components, but its own name (the translation key `item.myplugin.tin_ingot`, or
    /// `block.myplugin.tin_block` for one that places a block) and model. See [`Load::block`] for
    /// an example and what holds for both.
    pub fn item(&mut self, name: impl Into<String>, like: impl Into<String>) -> NewItem<'_> {
        NewItem {
            name: name.into(),
            like: like.into(),
            block: String::new(),
            max_stack_size: 0,
            _load: PhantomData,
        }
    }
}

/// A block to add ([`Load::block`](crate::Load::block)).
#[derive(Debug)]
#[must_use = "a block is not added until `register`"]
pub struct NewBlock<'l> {
    name: String,
    like: String,
    /// Name, values, default.
    properties: Vec<(String, Vec<String>, String)>,
    hardness: Option<f32>,
    blast_resistance: Option<f32>,
    light: Option<u32>,
    _load: PhantomData<&'l mut ()>,
}

/// The ids of an added block. They are final, but the server knows the block only once all plugins
/// are loaded: use its states and its name with other functions from `enable` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddedBlock {
    /// Its id in the `minecraft:block` registry.
    pub id: u32,
    /// Its first state; the others have the ids after it. They count through the properties sorted
    /// by name, the last one fastest, each through its values in order.
    pub first_state: BlockState,
    /// How many states it has.
    pub state_count: u32,
    /// Its default state.
    pub default_state: BlockState,
}

impl NewBlock<'_> {
    /// Gives the block a property with its values in order and the one of the default state. With
    /// the name and values of a Vanilla property (`lit` with `true` and `false`, in this order) it
    /// is that property for the game too, which turns a `facing` with a structure, for example.
    pub fn property<S: Into<String>>(
        mut self,
        name: impl Into<String>,
        values: impl IntoIterator<Item = S>,
        default: impl Into<String>,
    ) -> Self {
        let values = values.into_iter().map(Into::into).collect();
        self.properties.push((name.into(), values, default.into()));
        self
    }

    /// How long it takes to break (stone 1.5, iron block 5); -1 for never.
    pub fn hardness(mut self, hardness: f32) -> Self {
        self.hardness = Some(hardness);
        self
    }

    /// How well it withstands explosions (stone 6, obsidian 1200).
    pub fn blast_resistance(mut self, resistance: f32) -> Self {
        self.blast_resistance = Some(resistance);
        self
    }

    /// The light every state gives off, 0 to 15.
    pub fn light(mut self, light: u32) -> Self {
        self.light = Some(light);
        self
    }

    /// Adds the block.
    ///
    /// # Errors
    /// [`InvalidArgument`](crate::ErrorCode::InvalidArgument) for a name, property or number that
    /// is not valid, a name that is taken or an unknown Vanilla block;
    /// [`Limit`](crate::ErrorCode::Limit) when no ids are left;
    /// [`WrongPhase`](crate::ErrorCode::WrongPhase) when the server's blocks are fixed: the plugin
    /// is turned on while the server runs (it starts with the next start then).
    pub fn register(self) -> Result<AddedBlock> {
        let values: Vec<Vec<Str>> = self
            .properties
            .iter()
            .map(|(_, values, _)| values.iter().map(|v| Str::new(v)).collect())
            .collect();
        let properties: Vec<BlockProperty> = self
            .properties
            .iter()
            .zip(&values)
            .map(|((name, _, default), values)| BlockProperty {
                name: Str::new(name),
                values: Items::new(values),
                default_value: Str::new(default),
            })
            .collect();
        let fields = [
            (self.hardness.is_some(), block_field::HARDNESS),
            (
                self.blast_resistance.is_some(),
                block_field::BLAST_RESISTANCE,
            ),
            (self.light.is_some(), block_field::LIGHT_EMISSION),
        ]
        .into_iter()
        .filter(|&(set, _)| set)
        .fold(0, |fields, (_, field)| fields | field);
        let spec = BlockRegistration {
            size: abi::size_of::<BlockRegistration>(),
            fields,
            name: Str::new(&self.name),
            like: Str::new(&self.like),
            properties: Items::new(&properties),
            hardness: self.hardness.unwrap_or_default(),
            blast_resistance: self.blast_resistance.unwrap_or_default(),
            light_emission: self.light.unwrap_or_default(),
        };
        // SAFETY: the strings and lists of the record outlive the call.
        let block = unsafe { raw::data::register_block(&spec) }?;
        Ok(AddedBlock {
            id: block.id,
            first_state: BlockState(block.first_state),
            state_count: block.state_count,
            default_state: BlockState(block.default_state),
        })
    }
}

/// An item to add ([`Load::item`](crate::Load::item)).
#[derive(Debug)]
#[must_use = "an item is not added until `register`"]
pub struct NewItem<'l> {
    name: String,
    like: String,
    block: String,
    max_stack_size: u32,
    _load: PhantomData<&'l mut ()>,
}

impl NewItem<'_> {
    /// Lets the item place a block, usually the plugin's own of the same name, registered before
    /// it. Without this the item places nothing, also when the Vanilla item does.
    pub fn places(mut self, block: impl Into<String>) -> Self {
        self.block = block.into();
        self
    }

    /// How many fit in one stack, 1 to 99.
    pub fn max_stack_size(mut self, size: u32) -> Self {
        self.max_stack_size = size;
        self
    }

    /// Adds the item and returns its id in the `minecraft:item` registry, which is final.
    ///
    /// # Errors
    /// As [`NewBlock::register`]; also `InvalidArgument` when the block it places does not exist.
    pub fn register(self) -> Result<u32> {
        let spec = ItemRegistration {
            size: abi::size_of::<ItemRegistration>(),
            max_stack_size: self.max_stack_size,
            name: Str::new(&self.name),
            like: Str::new(&self.like),
            block: Str::new(&self.block),
        };
        // SAFETY: the strings of the record outlive the call.
        unsafe { raw::data::register_item(&spec) }
    }
}
