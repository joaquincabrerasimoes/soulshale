//! Blocks and items added at startup, behind the generated Vanilla tables.
//!
//! A [`Content`] collects the additions and [`Content::install`] publishes them once, before the
//! server reads any table. Added entries take the ids after Vanilla's, in the order they were
//! added, so Vanilla's ids never move. The accessors of [`BlockId`], [`BlockState`] and
//! [`ItemId`] look into Vanilla's static tables first and come here only for an id those do not
//! have: without added content nothing changes, and Vanilla's entries never pay for it.
//!
//! The published tables live as long as the process, like the static ones they extend. So all
//! servers of a process share one content, settled by the first of them: [`Content::install`] adds
//! some, [`settle`] says that there is none, and afterwards nothing can be added.

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::block::{
    BLOCK_COUNT, BLOCKS, BlockId, BlockInfo, BlockState, CollisionGrid, PROPERTIES, PropertyInfo,
    PropertySlot, STATE_COUNT, Shape, StateMisc,
};
use crate::fluid::FluidState;
use crate::item::{ITEMS, ItemId, ItemInfo};

/// Ids are 16 bits wide and the last one means "none" in the tables.
const MAX_IDS: usize = u16::MAX as usize;

/// Why content was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentError {
    /// Not a full `namespace:path` identifier.
    InvalidName(String),
    /// The registry has an entry of this name.
    Duplicate(String),
    /// A property without values, with repeated values or repeated in its block.
    InvalidProperty { block: String, property: String },
    /// The default value of a property is not one of its values.
    InvalidDefault { block: String, property: String },
    /// More blocks, block states or items than ids.
    TooMany(&'static str),
    /// The process has its content already: it was installed, or a server runs without any.
    AlreadyInstalled,
}

impl fmt::Display for ContentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(f, "{name:?} is not a namespace:path identifier"),
            Self::Duplicate(name) => write!(f, "{name} is registered already"),
            Self::InvalidProperty { block, property } => {
                write!(f, "property {property:?} of {block} is not valid")
            }
            Self::InvalidDefault { block, property } => {
                write!(
                    f,
                    "the default of property {property:?} of {block} is not a value"
                )
            }
            Self::TooMany(what) => write!(f, "more {what} than the {MAX_IDS} ids there are"),
            Self::AlreadyInstalled => {
                f.write_str("the blocks and items of this process are fixed already")
            }
        }
    }
}

impl std::error::Error for ContentError {}

/// A block state property of an added block. One with the name and values of a Vanilla property
/// is that property, and the typed handles of [`crate::block::property`] read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyDef {
    pub name: String,
    pub values: Vec<String>,
    /// The value of the block's default state.
    pub default: String,
}

/// A block to add.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockDef {
    /// The full registry name, e.g. `mymod:tin_ore`.
    pub name: String,
    pub properties: Vec<PropertyDef>,
    /// The Vanilla state whose shapes, sounds, light and other facts every state starts with.
    pub like: BlockState,
    /// Destroy time, `None` for that of `like` (`-1.0`: unbreakable).
    pub hardness: Option<f32>,
    pub blast_resistance: Option<f32>,
    /// Light the block gives off (0 to 15).
    pub light_emission: Option<u8>,
}

impl BlockDef {
    /// A block with the facts of `like` and no properties.
    pub fn new(name: impl Into<String>, like: BlockState) -> Self {
        Self {
            name: name.into(),
            properties: Vec::new(),
            like,
            hardness: None,
            blast_resistance: None,
            light_emission: None,
        }
    }
}

/// An item to add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemDef {
    /// The full registry name, e.g. `mymod:tin_ingot`.
    pub name: String,
    /// The Vanilla item whose default components it starts with.
    pub like: ItemId,
    /// The block it places.
    pub block: Option<BlockId>,
    pub max_stack_size: Option<u8>,
}

impl ItemDef {
    /// An item with the facts of `like` that places nothing.
    pub fn new(name: impl Into<String>, like: ItemId) -> Self {
        Self {
            name: name.into(),
            like,
            block: None,
            max_stack_size: None,
        }
    }
}

/// The facts of one added block state: what the `STATE_*` tables hold of Vanilla's.
#[derive(Debug)]
pub(crate) struct StateFacts {
    pub block: u16,
    pub flags: u32,
    /// Emission in the high four bits, dampening in the low ones.
    pub light: u8,
    pub fluid: FluidState,
    pub shapes: [Shape; 6],
    pub grid: Option<&'static CollisionGrid>,
    pub misc: StateMisc,
}

/// Content that is not installed yet, and the published tables once it is.
#[derive(Debug, Default)]
pub struct Content {
    blocks: Vec<BlockInfo>,
    states: Vec<StateFacts>,
    properties: Vec<PropertyInfo>,
    items: Vec<ItemInfo>,
    /// What each block was added with ([`installed_block`]).
    block_defs: Vec<BlockDef>,
    /// What each item was added with ([`item_template`], [`installed_item`]).
    item_defs: Vec<ItemDef>,
    block_names: HashMap<&'static str, u16>,
    item_names: HashMap<&'static str, u16>,
}

static INSTALLED: OnceLock<Content> = OnceLock::new();

/// Whether the content of the process is fixed: installed, or none ([`settle`]).
static SETTLED: AtomicBool = AtomicBool::new(false);

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

/// The id at `index`, if ids reach that far.
fn id(index: usize, what: &'static str) -> Result<u16, ContentError> {
    u16::try_from(index)
        .ok()
        .filter(|&id| usize::from(id) < MAX_IDS)
        .ok_or(ContentError::TooMany(what))
}

impl Content {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a block and returns the id it has once the content is installed. An error adds
    /// nothing.
    pub fn block(&mut self, def: &BlockDef) -> Result<BlockId, ContentError> {
        check_name(&def.name, &crate::registry::BLOCK, &self.block_names)?;
        let block = id(BLOCK_COUNT + self.blocks.len(), "blocks")?;
        let first = STATE_COUNT + self.states.len();

        // Vanilla's order: properties by name, the last one varies fastest.
        let mut defs: Vec<&PropertyDef> = def.properties.iter().collect();
        defs.sort_by(|a, b| a.name.cmp(&b.name));
        let mut count = 1usize;
        let mut default = 0usize;
        for (i, p) in defs.iter().enumerate() {
            let repeated = i > 0 && defs[i - 1].name == p.name;
            if repeated || !valid_property(p) {
                return Err(ContentError::InvalidProperty {
                    block: def.name.clone(),
                    property: p.name.clone(),
                });
            }
            let Some(value) = p.values.iter().position(|v| *v == p.default) else {
                return Err(ContentError::InvalidDefault {
                    block: def.name.clone(),
                    property: p.name.clone(),
                });
            };
            count = count
                .checked_mul(p.values.len())
                .filter(|&n| n <= MAX_IDS)
                .ok_or(ContentError::TooMany("block states"))?;
            default = default * p.values.len() + value;
        }
        id(first + count - 1, "block states")?;
        let first_state = id(first, "block states")?;
        let state_count = id(count, "block states")?;
        let default_state = id(first + default, "block states")?;

        let mut stride = count;
        let mut properties = Vec::with_capacity(defs.len());
        let mut slots = Vec::new();
        for p in defs {
            stride /= p.values.len();
            let index = self.property(p)?;
            properties.push(index);
            if let Some(slot) = vanilla_slot(index) {
                slots.push(slot.with_stride(id(stride, "block states")?));
            }
        }

        let like = def.like;
        let base = like.block().info();
        let hardness = def.hardness.unwrap_or(like.misc().destroy_speed);
        let light = def
            .light_emission
            .map_or(like.light_emission(), |l| l.min(15))
            << 4
            | like.light_dampening();
        for _ in 0..count {
            self.states.push(StateFacts {
                block,
                flags: like.flags(),
                light,
                fluid: like.fluid_state(),
                shapes: [
                    like.collision_shape(),
                    like.outline_shape(),
                    like.interaction_shape(),
                    like.support_shape(),
                    like.visual_shape(),
                    like.occlusion_shape(),
                ],
                grid: like.collision_grid(),
                misc: StateMisc {
                    destroy_speed: hardness,
                    ..*like.misc()
                },
            });
        }
        let name = leak(&def.name);
        self.blocks.push(BlockInfo {
            name,
            first_state,
            state_count,
            default_state,
            properties: Vec::leak(properties),
            slots: Vec::leak(slots),
            hardness,
            blast_resistance: def.blast_resistance.unwrap_or(base.blast_resistance),
            item: u16::MAX,
            block_entity: u16::MAX,
            ..*base
        });
        self.block_defs.push(def.clone());
        self.block_names.insert(name, block);
        Ok(BlockId(block))
    }

    /// Adds an item and returns the id it has once the content is installed. The first item
    /// that places an added block becomes the block's item. An error adds nothing.
    pub fn item(&mut self, def: &ItemDef) -> Result<ItemId, ContentError> {
        check_name(&def.name, &crate::registry::ITEM, &self.item_names)?;
        let item = id(ITEMS.len() + self.items.len(), "items")?;
        let base = def.like.info();
        let name = leak(&def.name);
        self.items.push(ItemInfo {
            name,
            block: def.block.map_or(u16::MAX, |b| b.0),
            max_stack_size: def.max_stack_size.unwrap_or(base.max_stack_size),
            ..*base
        });
        self.item_defs.push(def.clone());
        self.item_names.insert(name, item);
        let added = def
            .block
            .and_then(|b| usize::from(b.0).checked_sub(BLOCK_COUNT))
            .and_then(|i| self.blocks.get_mut(i));
        if let Some(block) = added
            && block.item == u16::MAX
        {
            block.item = item;
        }
        Ok(ItemId(item))
    }

    /// The added block of the full name `name`.
    pub fn block_id(&self, name: &str) -> Option<BlockId> {
        self.block_names.get(name).copied().map(BlockId)
    }

    /// The states of the block `id` of this content: the first one, their number and the default
    /// one.
    pub fn states_of(&self, id: BlockId) -> Option<(BlockState, u16, BlockState)> {
        let index = usize::from(id.0).checked_sub(BLOCK_COUNT)?;
        self.blocks.get(index).map(states)
    }

    /// Whether nothing was added.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.items.is_empty()
    }

    /// Publishes the content for the whole process. It must run before anything sizes a table
    /// by the number of blocks, states or items, so before the server is built.
    pub fn install(self) -> Result<(), ContentError> {
        if SETTLED.swap(true, Ordering::AcqRel) {
            return Err(ContentError::AlreadyInstalled);
        }
        INSTALLED
            .set(self)
            .map_err(|_| ContentError::AlreadyInstalled)
    }

    /// The index of the property of `def`: Vanilla's or an added one with the same name and
    /// values, else a new one.
    fn property(&mut self, def: &PropertyDef) -> Result<u16, ContentError> {
        let same = |p: &PropertyInfo| {
            p.name == def.name
                && p.values
                    .iter()
                    .copied()
                    .eq(def.values.iter().map(String::as_str))
        };
        if let Some(i) = PROPERTIES.iter().chain(&self.properties).position(same) {
            return id(i, "block state properties");
        }
        let index = id(
            PROPERTIES.len() + self.properties.len(),
            "block state properties",
        )?;
        self.properties.push(PropertyInfo {
            name: leak(&def.name),
            values: Vec::leak(def.values.iter().map(|v| leak(v)).collect()),
            // Only the typed handles read these, and they are of Vanilla's properties.
            ordinals: &[],
            indices: &[],
        });
        Ok(index)
    }
}

/// Fixes that nothing is added, unless content was installed: a server starts and builds its
/// tables, which are of the whole process.
pub fn settle() {
    SETTLED.store(true, Ordering::Release);
}

/// Whether the content of the process is fixed, so that nothing can be installed any more.
pub fn is_settled() -> bool {
    SETTLED.load(Ordering::Acquire)
}

fn states(info: &BlockInfo) -> (BlockState, u16, BlockState) {
    (
        BlockState(info.first_state),
        info.state_count,
        BlockState(info.default_state),
    )
}

/// The installed block that was added with exactly `def`.
pub fn installed_block(def: &BlockDef) -> Option<BlockId> {
    let content = INSTALLED.get()?;
    let id = content.block_id(&def.name)?;
    let index = usize::from(id.0).checked_sub(BLOCK_COUNT)?;
    (content.block_defs.get(index)? == def).then_some(id)
}

/// The installed item that was added with exactly `def`.
pub fn installed_item(def: &ItemDef) -> Option<ItemId> {
    let content = INSTALLED.get()?;
    let id = content.item_names.get(def.name.as_str()).copied()?;
    let index = usize::from(id).checked_sub(ITEMS.len())?;
    (content.item_defs.get(index)? == def).then_some(ItemId(id))
}

fn check_name(
    name: &str,
    vanilla: &crate::registry::Registry,
    added: &HashMap<&'static str, u16>,
) -> Result<(), ContentError> {
    if !full_identifier(name) {
        return Err(ContentError::InvalidName(name.to_owned()));
    }
    if added.contains_key(name) || vanilla.id(name).is_some() {
        return Err(ContentError::Duplicate(name.to_owned()));
    }
    Ok(())
}

/// Whether `name` is an identifier (`Identifier.isValidNamespace`, `isValidPath`) that names its
/// namespace.
fn full_identifier(name: &str) -> bool {
    let char = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-.".contains(&b);
    name.split_once(':').is_some_and(|(namespace, path)| {
        !namespace.is_empty()
            && !path.is_empty()
            && namespace.bytes().all(char)
            && path.bytes().all(|b| char(b) || b == b'/')
    })
}

/// Vanilla's rule for property names and values (`StateDefinition.NAME_PATTERN`), at least one
/// value and none twice.
fn valid_property(def: &PropertyDef) -> bool {
    let word = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    let mut seen = std::collections::HashSet::new();
    word(&def.name)
        && !def.values.is_empty()
        && def.values.iter().all(|v| word(v) && seen.insert(v))
}

/// A slot of the Vanilla property `index` in some block that has it.
fn vanilla_slot(index: u16) -> Option<PropertySlot> {
    BLOCKS
        .iter()
        .flat_map(|b| b.slots)
        .find(|s| s.property_index() == index)
        .copied()
}

/// The added entry at `index` of a table whose first `vanilla` entries are static.
#[inline]
fn added<T>(
    table: impl FnOnce(&'static Content) -> &'static [T],
    vanilla: usize,
    index: usize,
) -> Option<&'static T> {
    table(INSTALLED.get()?).get(index.checked_sub(vanilla)?)
}

#[cold]
pub(crate) fn block(id: u16) -> Option<&'static BlockInfo> {
    added(|c| &c.blocks, BLOCK_COUNT, usize::from(id))
}

#[cold]
pub(crate) fn state(id: u16) -> Option<&'static StateFacts> {
    added(|c| &c.states, STATE_COUNT, usize::from(id))
}

#[cold]
pub(crate) fn item(id: u16) -> Option<&'static ItemInfo> {
    added(|c| &c.items, ITEMS.len(), usize::from(id))
}

/// A block state property by its index in [`BlockInfo::properties`].
#[inline]
pub(crate) fn property(index: u16) -> &'static PropertyInfo {
    let i = usize::from(index);
    PROPERTIES
        .get(i)
        .or_else(|| added(|c| &c.properties, PROPERTIES.len(), i))
        .unwrap_or(&PROPERTIES[0])
}

/// How many entries were added to the static registry `registry`.
pub(crate) fn added_len(registry: &str) -> usize {
    INSTALLED.get().map_or(0, |c| match registry {
        "minecraft:block" => c.blocks.len(),
        "minecraft:item" => c.items.len(),
        _ => 0,
    })
}

/// The id of the added entry with the full name `name`.
#[cold]
pub(crate) fn added_id(registry: &str, name: &str) -> Option<u16> {
    let c = INSTALLED.get()?;
    match registry {
        "minecraft:block" => c.block_names.get(name).copied(),
        "minecraft:item" => c.item_names.get(name).copied(),
        _ => None,
    }
}

/// The name of the added entry with id `id`.
#[cold]
pub(crate) fn added_name(registry: &str, id: u16) -> Option<&'static str> {
    match registry {
        "minecraft:block" => block(id).map(|b| b.name),
        "minecraft:item" => item(id).map(|i| i.name),
        _ => None,
    }
}

/// Every block in id order, Vanilla's and added ones.
pub fn blocks() -> impl Iterator<Item = &'static BlockInfo> {
    let added: &[BlockInfo] = INSTALLED.get().map_or(&[], |c| &c.blocks);
    BLOCKS.iter().chain(added)
}

/// The Vanilla item whose default components an added item starts with.
pub fn item_template(item: ItemId) -> Option<ItemId> {
    added(|c| &c.item_defs, ITEMS.len(), usize::from(item.0)).map(|def| def.like)
}

/// Number of block states, Vanilla's and added ones.
pub fn state_count() -> usize {
    STATE_COUNT + INSTALLED.get().map_or(0, |c| c.states.len())
}

/// Number of blocks, Vanilla's and added ones.
pub fn block_count() -> usize {
    BLOCK_COUNT + INSTALLED.get().map_or(0, |c| c.blocks.len())
}

/// Number of items, Vanilla's and added ones.
pub fn item_count() -> usize {
    ITEMS.len() + INSTALLED.get().map_or(0, |c| c.items.len())
}
