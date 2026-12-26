//! Embed the application icon into the Windows PE resource section.
//!
//! The icon artwork is generated from code (`src/icon.rs`, shared with the
//! application via `#[path]`), so the repository carries no binary icon
//! assets and stays fully text. No external resource compiler
//! (rc.exe / windres / llvm-rc) is required: this script generates the
//! multi-size ICO bytes, parses them back, and emits a small COFF object
//! whose single `.rsrc` section holds the RT_ICON images plus the
//! RT_GROUP_ICON directory, then asks the linker to include it. That keeps
//! cross-compiling from Linux (zig cc) and native Windows builds identical.
//! Non-Windows targets are a no-op.

use std::path::PathBuf;

#[allow(dead_code)] // render_rgba is used by the application side
#[path = "src/icon.rs"]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = icon::ico_bytes();
    let object = build_resource_object(&ico);
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let obj_path = out_dir.join("routeforgers_icon_res.o");
    std::fs::write(&obj_path, object).expect("write icon resource object");
    println!("cargo:rustc-link-arg-bins={}", obj_path.display());
}

struct IcoEntry {
    header12: [u8; 12], // ICONDIRENTRY without the file offset
    data: Vec<u8>,
}

fn parse_ico(ico: &[u8]) -> Vec<IcoEntry> {
    assert!(ico.len() >= 6, "ico too small");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let kind = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert_eq!(reserved, 0, "ico reserved field");
    assert_eq!(kind, 1, "ico type must be icon");
    assert!(count > 0, "ico has no images");
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let off = 6 + i * 16;
        let mut header12 = [0u8; 12];
        header12.copy_from_slice(&ico[off..off + 12]);
        let size = u32::from_le_bytes(ico[off + 8..off + 12].try_into().unwrap()) as usize;
        let data_off = u32::from_le_bytes(ico[off + 12..off + 16].try_into().unwrap()) as usize;
        entries.push(IcoEntry {
            header12,
            data: ico[data_off..data_off + size].to_vec(),
        });
    }
    entries
}

fn align_up(v: usize, a: usize) -> usize {
    v.div_ceil(a) * a
}

/// Build the `.rsrc` section bytes plus relocation offsets (positions of
/// IMAGE_RESOURCE_DATA_ENTRY.OffsetToData fields, stored value = offset of
/// the blob inside the section; ADDR32NB reloc adds the section RVA).
fn build_rsrc_section(entries: &[IcoEntry]) -> (Vec<u8>, Vec<u32>) {
    let n = entries.len();
    const LANG: u32 = 0x0409; // en-US
    const RT_ICON: u32 = 3;
    const RT_GROUP_ICON: u32 = 14;

    // Layout: root dir | type-3 name dir | type-14 name dir | lang dirs |
    // data entries | blobs.
    let root_off = 0usize;
    let type3_dir_off = root_off + 16 + 2 * 8;
    let type14_dir_off = type3_dir_off + 16 + n * 8;
    let lang_dirs_off = type14_dir_off + 16 + 8;
    let data_entries_off = lang_dirs_off + (n + 1) * (16 + 8);
    let blobs_off = align_up(data_entries_off + (n + 1) * 16, 8);

    // Group blob: ICONDIR + 14-byte entries (file offset replaced by ID).
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(n as u16).to_le_bytes());
    for (i, e) in entries.iter().enumerate() {
        group.extend_from_slice(&e.header12);
        group.extend_from_slice(&((i + 1) as u16).to_le_bytes());
    }

    let mut blob_offsets = Vec::with_capacity(n + 1);
    let mut cursor = blobs_off;
    for e in entries {
        cursor = align_up(cursor, 8);
        blob_offsets.push(cursor);
        cursor += e.data.len();
    }
    cursor = align_up(cursor, 8);
    let group_blob_off = cursor;
    cursor += group.len();
    let section_len = cursor;

    let mut s = vec![0u8; section_len];
    let put_u32 = |s: &mut [u8], off: usize, v: u32| {
        s[off..off + 4].copy_from_slice(&v.to_le_bytes());
    };
    // Directory header helper: id-entry count at +14.
    let dir_header = |s: &mut [u8], off: usize, id_entries: u16| {
        s[off + 14..off + 16].copy_from_slice(&id_entries.to_le_bytes());
    };
    let dir_entry = |s: &mut [u8], off: usize, name: u32, target: usize, is_dir: bool| {
        s[off..off + 4].copy_from_slice(&name.to_le_bytes());
        let v = if is_dir {
            (target as u32) | 0x8000_0000
        } else {
            target as u32
        };
        s[off + 4..off + 8].copy_from_slice(&v.to_le_bytes());
    };

    // Root: two type entries (must be sorted by ID: 3 then 14).
    dir_header(&mut s, root_off, 2);
    dir_entry(&mut s, root_off + 16, RT_ICON, type3_dir_off, true);
    dir_entry(&mut s, root_off + 24, RT_GROUP_ICON, type14_dir_off, true);
    // Type 3: one name entry per image, IDs 1..=n.
    dir_header(&mut s, type3_dir_off, n as u16);
    for i in 0..n {
        dir_entry(
            &mut s,
            type3_dir_off + 16 + i * 8,
            (i + 1) as u32,
            lang_dirs_off + i * 24,
            true,
        );
    }
    // Type 14: single group, ID 1.
    dir_header(&mut s, type14_dir_off, 1);
    dir_entry(&mut s, type14_dir_off + 16, 1, lang_dirs_off + n * 24, true);
    // Language dirs + data entries.
    let mut relocations = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let lang_off = lang_dirs_off + i * 24;
        dir_header(&mut s, lang_off, 1);
        let data_entry_off = data_entries_off + i * 16;
        dir_entry(&mut s, lang_off + 16, LANG, data_entry_off, false);
        let (blob_off, blob_len) = if i < n {
            (blob_offsets[i], entries[i].data.len())
        } else {
            (group_blob_off, group.len())
        };
        put_u32(&mut s, data_entry_off, blob_off as u32); // OffsetToData (relocated)
        put_u32(&mut s, data_entry_off + 4, blob_len as u32); // Size
        put_u32(&mut s, data_entry_off + 8, 0); // CodePage
        put_u32(&mut s, data_entry_off + 12, 0); // Reserved
        relocations.push(data_entry_off as u32);
    }
    // Blobs.
    for (i, e) in entries.iter().enumerate() {
        s[blob_offsets[i]..blob_offsets[i] + e.data.len()].copy_from_slice(&e.data);
    }
    s[group_blob_off..group_blob_off + group.len()].copy_from_slice(&group);
    (s, relocations)
}

/// Wrap the `.rsrc` section in a minimal AMD64 COFF object.
fn build_resource_object(ico: &[u8]) -> Vec<u8> {
    let entries = parse_ico(ico);
    let (section, relocations) = build_rsrc_section(&entries);

    let header_len = 20 + 40;
    let raw_off = align_up(header_len, 8);
    let reloc_off = raw_off + section.len();
    let symbol_off = reloc_off + relocations.len() * 10;

    let mut out = vec![0u8; symbol_off + 36 + 4];
    // COFF header.
    out[0..2].copy_from_slice(&0x8664u16.to_le_bytes()); // Machine: AMD64
    out[2..4].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    out[8..12].copy_from_slice(&(symbol_off as u32).to_le_bytes());
    out[12..16].copy_from_slice(&2u32.to_le_bytes()); // symbol + aux
                                                      // Section header.
    let sh = 20;
    out[sh..sh + 5].copy_from_slice(b".rsrc");
    out[sh + 8..sh + 12].copy_from_slice(&(section.len() as u32).to_le_bytes()); // VirtualSize
    out[sh + 16..sh + 20].copy_from_slice(&(section.len() as u32).to_le_bytes()); // SizeOfRawData
    out[sh + 20..sh + 24].copy_from_slice(&(raw_off as u32).to_le_bytes());
    out[sh + 24..sh + 28].copy_from_slice(&(reloc_off as u32).to_le_bytes());
    out[sh + 32..sh + 34].copy_from_slice(&(relocations.len() as u16).to_le_bytes());
    out[sh + 36..sh + 40].copy_from_slice(&0x4000_0040u32.to_le_bytes()); // INITIALIZED_DATA | MEM_READ
                                                                          // Raw section data.
    out[raw_off..raw_off + section.len()].copy_from_slice(&section);
    // Relocations: ADDR32NB against the section symbol (index 0).
    for (i, field_off) in relocations.iter().enumerate() {
        let r = reloc_off + i * 10;
        out[r..r + 4].copy_from_slice(&field_off.to_le_bytes());
        out[r + 4..r + 8].copy_from_slice(&0u32.to_le_bytes());
        out[r + 8..r + 10].copy_from_slice(&0x0003u16.to_le_bytes());
    }
    // Section symbol + aux entry.
    let sym = symbol_off;
    out[sym..sym + 5].copy_from_slice(b".rsrc");
    out[sym + 12..sym + 14].copy_from_slice(&1i16.to_le_bytes()); // SectionNumber
    out[sym + 16] = 3; // StorageClass: STATIC
    out[sym + 17] = 1; // NumberOfAuxSymbols
    let aux = sym + 18;
    out[aux..aux + 4].copy_from_slice(&(section.len() as u32).to_le_bytes());
    out[aux + 4..aux + 6].copy_from_slice(&(relocations.len() as u16).to_le_bytes());
    // String table: size only.
    let strtab = aux + 18;
    out[strtab..strtab + 4].copy_from_slice(&4u32.to_le_bytes());
    out
}
