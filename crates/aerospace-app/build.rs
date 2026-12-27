use std::env;
use std::fs;
use std::path::PathBuf;

/// Embeds `aerospace-win.manifest` as a Win32 `RT_MANIFEST` (type 24, id 1) COFF `.rsrc` object
/// into the `aerospace-win` binary without requiring external `rc.exe` or `windres`.
fn main() {
    println!("cargo:rerun-if-changed=aerospace-win.manifest");
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let (machine, reloc_type): (u16, u16) = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => (0x8664, 3),  // IMAGE_FILE_MACHINE_AMD64, IMAGE_REL_AMD64_ADDR32NB
        Ok("aarch64") => (0xAA64, 2), // IMAGE_FILE_MACHINE_ARM64, IMAGE_REL_ARM64_ADDR32NB
        Ok("x86") => (0x014C, 7),     // IMAGE_FILE_MACHINE_I386, IMAGE_REL_I386_DIR32NB
        _ => return,
    };

    let manifest = fs::read("aerospace-win.manifest").expect("read aerospace-win.manifest");
    let obj = build_manifest_coff_object(machine, reloc_type, &manifest);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let obj_path = out_dir.join("aerospace-win-manifest.o");
    fs::write(&obj_path, obj).expect("write manifest COFF object");

    println!("cargo:rustc-link-arg-bin=aerospace-win={}", obj_path.display());
}

fn push_dir(buf: &mut Vec<u8>, id: u32, offset_or_subdir: u32) {
    // IMAGE_RESOURCE_DIRECTORY (16 bytes): 1 ID entry, 0 named entries.
    buf.extend_from_slice(&[0u8; 14]);
    buf.extend_from_slice(&1u16.to_le_bytes());
    // IMAGE_RESOURCE_DIRECTORY_ENTRY (8 bytes).
    buf.extend_from_slice(&id.to_le_bytes());
    buf.extend_from_slice(&offset_or_subdir.to_le_bytes());
}

fn build_manifest_coff_object(machine: u16, reloc_type: u16, manifest: &[u8]) -> Vec<u8> {
    // Build `.rsrc` section payload:
    //   0..24:  Type dir (RT_MANIFEST = 24 -> subdir at 24)
    //  24..48:  Name dir (ID = 1 -> subdir at 48)
    //  48..72:  Lang dir (en-US = 0x0409 -> data entry at 72)
    //  72..88:  IMAGE_RESOURCE_DATA_ENTRY (OffsetToData = 88, Size = manifest.len(), CodePage = 65001)
    //  88..:    Manifest XML bytes (4-byte padded)
    let mut rsrc = Vec::with_capacity(88 + manifest.len() + 4);
    push_dir(&mut rsrc, 24, 0x8000_0000 | 24);
    push_dir(&mut rsrc, 1, 0x8000_0000 | 48);
    push_dir(&mut rsrc, 0x0409, 72);

    let data_entry_offset = rsrc.len() as u32; // 72
    let data_offset = data_entry_offset + 16; // 88
    rsrc.extend_from_slice(&data_offset.to_le_bytes());
    rsrc.extend_from_slice(&(manifest.len() as u32).to_le_bytes());
    rsrc.extend_from_slice(&65001u32.to_le_bytes()); // UTF-8
    rsrc.extend_from_slice(&0u32.to_le_bytes());
    rsrc.extend_from_slice(manifest);
    while rsrc.len() % 4 != 0 {
        rsrc.push(0);
    }

    let raw_data_ptr: u32 = 20 + 40; // COFF header + 1 section header
    let reloc_ptr: u32 = raw_data_ptr + rsrc.len() as u32;
    let symtab_ptr: u32 = reloc_ptr + 10; // 1 IMAGE_RELOCATION entry (10 bytes)

    let mut obj = Vec::with_capacity(symtab_ptr as usize + 18 + 4);

    // COFF File Header (20 bytes)
    obj.extend_from_slice(&machine.to_le_bytes());
    obj.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    obj.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    obj.extend_from_slice(&symtab_ptr.to_le_bytes());
    obj.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    obj.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    obj.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // Section Header `.rsrc` (40 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    obj.extend_from_slice(&(rsrc.len() as u32).to_le_bytes());
    obj.extend_from_slice(&raw_data_ptr.to_le_bytes());
    obj.extend_from_slice(&reloc_ptr.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    obj.extend_from_slice(&1u16.to_le_bytes()); // NumberOfRelocations
    obj.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    obj.extend_from_slice(&0x4000_0040u32.to_le_bytes()); // CNT_INITIALIZED_DATA | MEM_READ

    // Section Raw Data
    obj.extend_from_slice(&rsrc);

    // Relocation Entry (10 bytes): relocate `OffsetToData` at offset 72 relative to `.rsrc`
    obj.extend_from_slice(&data_entry_offset.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes()); // SymbolTableIndex = 0 (.rsrc)
    obj.extend_from_slice(&reloc_type.to_le_bytes());

    // Symbol Table: 1 entry (18 bytes) for section `.rsrc`
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes()); // Value
    obj.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber = 1
    obj.extend_from_slice(&0u16.to_le_bytes()); // Type
    obj.push(3); // IMAGE_SYM_CLASS_STATIC
    obj.push(0); // NumberOfAuxSymbols

    // Empty String Table (4 bytes holding total size = 4)
    obj.extend_from_slice(&4u32.to_le_bytes());

    obj
}
