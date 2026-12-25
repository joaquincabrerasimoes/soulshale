//! A world's id table when the blocks added at startup change. Content is installed once per
//! process, so this is one test.

use std::fs;

use soulshale_data::block::ids;
use soulshale_data::content::{BlockDef, Content};
use soulshale_data::version::DATA_VERSION;
use soulshale_storage::compression::zstd_compress;
use soulshale_storage::format::{mark_own_format, stamp_current};
use soulshale_storage::upgrade::{id_table_path, id_table_text};

#[test]
fn a_world_opens_only_while_its_ids_keep_their_names() {
    let level = std::env::temp_dir().join(format!("soulshale-added-{}", std::process::id()));
    fs::create_dir_all(&level).unwrap();
    let path = id_table_path(&level, DATA_VERSION);
    let table = || {
        let text = zstd::decode_all(&*fs::read(&path).unwrap()).unwrap();
        String::from_utf8(text).unwrap()
    };
    let store = |text: &str| fs::write(&path, zstd_compress(text.as_bytes(), 3).unwrap());

    // A Vanilla world.
    mark_own_format(&level).unwrap();
    stamp_current(&level).unwrap();
    let vanilla = table();
    assert_eq!(vanilla, id_table_text());

    // It was saved with a block this server does not have.
    let foreign = vanilla.replace("[blocks]\n", "mod:gone\n[blocks]\n") + "mod:gone\n";
    store(&foreign).unwrap();
    let e = stamp_current(&level).unwrap_err();
    assert!(e.to_string().contains("other added blocks"), "{e}");
    assert_eq!(table(), foreign, "a refused world stays as it is");

    // New blocks after the known ones: the table grows.
    store(&vanilla).unwrap();
    let mut content = Content::new();
    let stone = ids::STONE.default_state();
    for name in ["mod:tin", "mod:lead"] {
        content.block(&BlockDef::new(name, stone)).unwrap();
    }
    content.install().unwrap();
    stamp_current(&level).unwrap();
    let grown = table();
    assert_eq!(grown, id_table_text());
    assert!(grown.contains("mod:lead\n"));
    stamp_current(&level).unwrap();

    // The same blocks in another order.
    let swapped = grown
        .replace("mod:tin\n", "mod:x\n")
        .replace("mod:lead\n", "mod:tin\n")
        .replace("mod:x\n", "mod:lead\n");
    store(&swapped).unwrap();
    assert!(stamp_current(&level).is_err());

    fs::remove_dir_all(&level).unwrap();
}
