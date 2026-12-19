//! Script de compilación en Rust puro (sin `[build-dependencies]`) para incrustar recursos
//! Win32 (`app.ico`, `dualzoom.manifest` y `VS_VERSIONINFO`) compatible con `x86_64` y `ARM64`.
//!
//! Estrategia:
//! 1. Si el entorno dispone de `rc.exe` / `llvm-rc.exe` (MSVC) o `windres.exe` (GNU), compila
//!    `assets/dualzoom.rc` con las herramientas oficiales.
//! 2. Si el entorno local no tiene SDK externo (p. ej. toolchain `-gnu` autocontenida), genera
//!    directamente un objeto COFF `.rsrc` válido en Rust puro (con `RT_ICON`, `RT_GROUP_ICON`,
//!    `RT_VERSION` y `RT_MANIFEST`) y lo enlaza en `dualzoom.exe`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_VERSION: u32 = 16;
const RT_MANIFEST: u32 = 24;
const LANG_EN_US: u32 = 0x0409;

fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    println!("cargo:rerun-if-changed=assets/dualzoom.rc");
    println!("cargo:rerun-if-changed=assets/dualzoom.manifest");
    println!("cargo:rerun-if-changed=assets/icons/app.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = manifest_dir.join("assets").join("dualzoom.rc");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    // Generar manifest y `version.h` sincronizados con `Cargo.toml`.
    let synced_manifest = write_synced_manifest(&manifest_dir, &out_dir);
    let version_header = write_version_header(&out_dir, synced_manifest.as_deref());

    // Ruta 1: compilador de recursos nativo del SDK si existe en el sistema (MSVC / CI / MSYS2).
    if rc_path.exists() {
        if target_env == "msvc" {
            if let Some(rc_bin) = find_msvc_rc(&target_arch) {
                let res_out = out_dir.join("dualzoom.res");
                let mut cmd = Command::new(&rc_bin);
                cmd.arg("/nologo");
                if version_header {
                    cmd.arg("/dDZ_HAS_VERSION_H").arg("/i").arg(&out_dir);
                }
                if cmd
                    .arg("/fo")
                    .arg(&res_out)
                    .arg(&rc_path)
                    .status()
                    .is_ok_and(|s| s.success())
                    && res_out.exists()
                {
                    println!("cargo:rustc-link-arg-bins={}", res_out.display());
                    return;
                }
            }
        } else if target_env == "gnu" {
            if let Some(windres_bin) = find_gnu_windres() {
                let obj_out = out_dir.join("dualzoom_res.o");
                let target_flag = if target_arch == "aarch64" {
                    "pe-arm64"
                } else {
                    "pe-x86-64"
                };
                let mut cmd = Command::new(&windres_bin);
                cmd.args(["-O", "coff", "-F", target_flag]);
                if version_header {
                    cmd.arg("-DDZ_HAS_VERSION_H").arg("-I").arg(&out_dir);
                }
                if cmd
                    .arg("-i")
                    .arg(&rc_path)
                    .arg("-o")
                    .arg(&obj_out)
                    .status()
                    .is_ok_and(|s| s.success())
                    && obj_out.exists()
                {
                    println!("cargo:rustc-link-arg-bins={}", obj_out.display());
                    return;
                }
            }
        }
    }

    // Ruta 2: emisor COFF `.rsrc` en Rust puro (cero herramientas externas).
    match emit_pure_rust_coff_resources(
        &manifest_dir,
        &out_dir,
        &target_arch,
        synced_manifest.as_deref(),
    ) {
        Ok(obj_path) => {
            println!("cargo:rustc-link-arg-bins={}", obj_path.display());
        }
        Err(err) => {
            panic!("Failed to embed Win32 resources: {err}");
        }
    }
}

fn find_msvc_rc(target_arch: &str) -> Option<PathBuf> {
    if is_executable_in_path("rc.exe") {
        return Some(PathBuf::from("rc.exe"));
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();

        let arch_order: &[&str] = if target_arch == "aarch64" {
            &["arm64", "x64", "x86"]
        } else {
            &["x64", "x86", "arm64"]
        };

        for ver_dir in versions {
            for arch in arch_order {
                let candidate = ver_dir.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    if is_executable_in_path("llvm-rc.exe") {
        return Some(PathBuf::from("llvm-rc.exe"));
    }
    None
}

fn find_gnu_windres() -> Option<PathBuf> {
    for candidate in [
        "windres.exe",
        "x86_64-w64-mingw32-windres.exe",
        "llvm-windres.exe",
    ] {
        if is_executable_in_path(candidate) {
            return Some(PathBuf::from(candidate));
        }
    }
    None
}

fn is_executable_in_path(name: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|dir| dir.join(name).is_file())
}

// ============================================================================
// Emisor COFF `.rsrc` en Rust puro (especificación PE/COFF de Microsoft)
// ============================================================================

struct ResourceLeaf {
    id: u32,
    data: Vec<u8>,
}

struct ResourceTypeGroup {
    type_id: u32,
    items: Vec<ResourceLeaf>,
}

fn emit_pure_rust_coff_resources(
    manifest_dir: &Path,
    out_dir: &Path,
    target_arch: &str,
    synced_manifest: Option<&Path>,
) -> Result<PathBuf, String> {
    let ico_path = manifest_dir.join("assets").join("icons").join("app.ico");
    let fallback_manifest = manifest_dir.join("assets").join("dualzoom.manifest");
    let manifest_path = synced_manifest.unwrap_or(&fallback_manifest);

    let ico_bytes =
        fs::read(&ico_path).map_err(|e| format!("error leyendo '{}': {e}", ico_path.display()))?;
    let manifest_bytes = fs::read(manifest_path)
        .map_err(|e| format!("error leyendo '{}': {e}", manifest_path.display()))?;

    let (icon_frames, group_icon_data) = parse_ico_for_pe(&ico_bytes)?;
    let version_data = build_vs_versioninfo();

    // Los grupos de tipo DEBEN ordenarse de forma ascendente por `type_id`.
    let groups = vec![
        ResourceTypeGroup {
            type_id: RT_ICON,
            items: icon_frames,
        },
        ResourceTypeGroup {
            type_id: RT_GROUP_ICON,
            items: vec![ResourceLeaf {
                id: 1,
                data: group_icon_data,
            }],
        },
        ResourceTypeGroup {
            type_id: RT_VERSION,
            items: vec![ResourceLeaf {
                id: 1,
                data: version_data,
            }],
        },
        ResourceTypeGroup {
            type_id: RT_MANIFEST,
            items: vec![ResourceLeaf {
                id: 1,
                data: manifest_bytes,
            }],
        },
    ];

    let (rsrc_bytes, reloc_offsets) = build_rsrc_section(&groups);
    let coff_bytes = wrap_rsrc_in_coff_object(&rsrc_bytes, &reloc_offsets, target_arch)?;

    let out_path = out_dir.join("dualzoom_rsrc.o");
    fs::write(&out_path, coff_bytes)
        .map_err(|e| format!("error escribiendo '{}': {e}", out_path.display()))?;
    Ok(out_path)
}

fn parse_ico_for_pe(ico: &[u8]) -> Result<(Vec<ResourceLeaf>, Vec<u8>), String> {
    if ico.len() < 6 {
        return Err("app.ico demasiado corto".to_string());
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if count == 0 || ico.len() < 6 + count * 16 {
        return Err("cabecera ICONDIR inválida en app.ico".to_string());
    }

    let mut frames = Vec::with_capacity(count);
    let mut group_dir = Vec::with_capacity(6 + count * 14);
    // GRPICONDIR header: reserved(0), type(1=icon), count
    group_dir.extend_from_slice(&0u16.to_le_bytes());
    group_dir.extend_from_slice(&1u16.to_le_bytes());
    group_dir.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let base = 6 + i * 16;
        let size =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                as usize;
        let offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;
        let end = offset
            .checked_add(size)
            .ok_or_else(|| "overflow en offset de app.ico".to_string())?;
        if end > ico.len() {
            return Err("frame fuera de límites en app.ico".to_string());
        }

        let icon_id = (i + 1) as u16;
        // GRPICONDIRENTRY: primeros 12 bytes idénticos a ICONDIRENTRY + nID (u16)
        group_dir.extend_from_slice(&ico[base..base + 12]);
        group_dir.extend_from_slice(&icon_id.to_le_bytes());

        frames.push(ResourceLeaf {
            id: icon_id as u32,
            data: ico[offset..end].to_vec(),
        });
    }

    Ok((frames, group_dir))
}

fn parse_pkg_version() -> (String, u16, u16, u16) {
    let ver_str = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.0.0".to_string());
    let core_ver = ver_str.split('-').next().unwrap_or("1.0.0");
    let mut parts = core_ver.split('.').filter_map(|p| p.parse::<u16>().ok());
    let major = parts.next().unwrap_or(1);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    (ver_str, major, minor, patch)
}

fn write_synced_manifest(manifest_dir: &Path, out_dir: &Path) -> Option<PathBuf> {
    let (_, major, minor, patch) = parse_pkg_version();
    let src_path = manifest_dir.join("assets").join("dualzoom.manifest");
    let raw = fs::read_to_string(&src_path).ok()?;
    let target_ver = format!("{major}.{minor}.{patch}.0");
    // Reemplaza únicamente el `version="..."` dentro de `<assemblyIdentity ...>`.
    let updated = if let Some(id_idx) = raw.find("<assemblyIdentity") {
        let after_id = &raw[id_idx..];
        if let Some(ver_rel) = after_id.find("version=\"") {
            let start = id_idx + ver_rel + "version=\"".len();
            if let Some(end_rel) = raw[start..].find('"') {
                let mut out = String::with_capacity(raw.len() + 8);
                out.push_str(&raw[..start]);
                out.push_str(&target_ver);
                out.push_str(&raw[start + end_rel..]);
                out
            } else {
                raw
            }
        } else {
            raw
        }
    } else {
        raw
    };
    let out_path = out_dir.join("dualzoom.manifest");
    fs::write(&out_path, updated).ok()?;
    Some(out_path)
}

fn write_version_header(out_dir: &Path, synced_manifest: Option<&Path>) -> bool {
    let (ver_str, major, minor, patch) = parse_pkg_version();
    let mut header =
        format!("#define DZ_VER_NUM {major},{minor},{patch},0\n#define DZ_VER_STR \"{ver_str}\"\n");
    if let Some(mp) = synced_manifest {
        let escaped = mp.to_string_lossy().replace('\\', "/");
        header.push_str(&format!("#define DZ_MANIFEST_PATH \"{escaped}\"\n"));
    }
    fs::write(out_dir.join("version.h"), header).is_ok()
}

fn build_vs_versioninfo() -> Vec<u8> {
    let (ver_str, major, minor, patch) = parse_pkg_version();

    let ver_ms: u32 = ((major as u32) << 16) | (minor as u32);
    let ver_ls: u32 = (patch as u32) << 16;

    let mut fixed = Vec::with_capacity(52);
    for word in [
        0xFEEF_04BDu32, // dwSignature
        0x0001_0000,    // dwStrucVersion
        ver_ms,         // dwFileVersionMS
        ver_ls,         // dwFileVersionLS
        ver_ms,         // dwProductVersionMS
        ver_ls,         // dwProductVersionLS
        0x0000_003F,    // dwFileFlagsMask
        0x0000_0000,    // dwFileFlags
        0x0004_0004,    // dwFileOS (VOS_NT_WINDOWS32)
        0x0000_0001,    // dwFileType (VFT_APP)
        0x0000_0000,    // dwFileSubtype
        0x0000_0000,    // dwFileDateMS
        0x0000_0000,    // dwFileDateLS
    ] {
        fixed.extend_from_slice(&word.to_le_bytes());
    }

    let entries = [
        ("CompanyName", "billorean"),
        (
            "FileDescription",
            "DualZoom - Trackpad pinch-to-zoom for your mouse",
        ),
        ("FileVersion", ver_str.as_str()),
        ("InternalName", "dualzoom"),
        (
            "LegalCopyright",
            "Copyright (C) 2026 billorean (GPL-3.0-or-later)",
        ),
        ("OriginalFilename", "dualzoom.exe"),
        ("ProductName", "DualZoom"),
        ("ProductVersion", ver_str.as_str()),
    ];

    let string_nodes: Vec<Vec<u8>> = entries
        .iter()
        .map(|(k, v)| version_text_node(k, v))
        .collect();
    let string_table = version_node("040904B0", &[], 0, 1, &string_nodes);
    let string_file_info = version_node("StringFileInfo", &[], 0, 1, &[string_table]);

    let translation_val: [u8; 4] = [0x09, 0x04, 0xB0, 0x04]; // 0x0409 (en-US), 1200 (Unicode)
    let var_node = version_node("Translation", &translation_val, 4, 0, &[]);
    let var_file_info = version_node("VarFileInfo", &[], 0, 1, &[var_node]);

    version_node(
        "VS_VERSION_INFO",
        &fixed,
        fixed.len() as u16,
        0,
        &[string_file_info, var_file_info],
    )
}

fn version_text_node(key: &str, value: &str) -> Vec<u8> {
    let utf16: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut bytes = Vec::with_capacity(utf16.len() * 2);
    for u in &utf16 {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    version_node(key, &bytes, utf16.len() as u16, 1, &[])
}

fn version_node(
    key: &str,
    value: &[u8],
    value_len_field: u16,
    w_type: u16,
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&0u16.to_le_bytes()); // wLength (backpatch)
    buf.extend_from_slice(&value_len_field.to_le_bytes());
    buf.extend_from_slice(&w_type.to_le_bytes());

    for u in key.encode_utf16().chain(std::iter::once(0)) {
        buf.extend_from_slice(&u.to_le_bytes());
    }

    if !value.is_empty() || !children.is_empty() {
        pad4(&mut buf);
    }
    if !value.is_empty() {
        buf.extend_from_slice(value);
    }
    for child in children {
        pad4(&mut buf);
        buf.extend_from_slice(child);
    }

    let len = buf.len() as u16;
    buf[0..2].copy_from_slice(&len.to_le_bytes());
    buf
}

fn build_rsrc_section(groups: &[ResourceTypeGroup]) -> (Vec<u8>, Vec<u32>) {
    // Calcular tamaños exactos de los 3 niveles de directorios + hojas `IMAGE_RESOURCE_DATA_ENTRY`.
    let total_items: usize = groups.iter().map(|g| g.items.len()).sum();

    let root_size = 16 + groups.len() * 8;
    let mut type_dir_offsets = Vec::with_capacity(groups.len());
    let mut cursor = root_size;
    for g in groups {
        type_dir_offsets.push(cursor);
        cursor += 16 + g.items.len() * 8;
    }

    let mut lang_dir_offsets = Vec::with_capacity(total_items);
    for _ in 0..total_items {
        lang_dir_offsets.push(cursor);
        cursor += 16 + 8; // 1 entrada de idioma (LANG_EN_US) por recurso
    }

    let leaf_table_start = cursor;
    cursor += total_items * 16; // `IMAGE_RESOURCE_DATA_ENTRY` = 16 bytes cada uno
    cursor = align4(cursor);

    let mut payload_offsets = Vec::with_capacity(total_items);
    for g in groups {
        for item in &g.items {
            payload_offsets.push(cursor as u32);
            cursor = align4(cursor + item.data.len());
        }
    }

    let mut buf = Vec::with_capacity(cursor);
    let mut relocs = Vec::with_capacity(total_items);

    // Nivel 1: Directorio raíz (por tipo de recurso)
    write_dir_header(&mut buf, groups.len() as u16);
    for (gi, g) in groups.iter().enumerate() {
        buf.extend_from_slice(&g.type_id.to_le_bytes());
        let sub_off = (type_dir_offsets[gi] as u32) | 0x8000_0000;
        buf.extend_from_slice(&sub_off.to_le_bytes());
    }

    // Nivel 2: Directorio por ID dentro de cada tipo
    let mut item_idx = 0usize;
    for g in groups {
        write_dir_header(&mut buf, g.items.len() as u16);
        for item in &g.items {
            buf.extend_from_slice(&item.id.to_le_bytes());
            let sub_off = (lang_dir_offsets[item_idx] as u32) | 0x8000_0000;
            buf.extend_from_slice(&sub_off.to_le_bytes());
            item_idx += 1;
        }
    }

    // Nivel 3: Directorio de idioma (1 entrada `LANG_EN_US` → hoja `IMAGE_RESOURCE_DATA_ENTRY`)
    for idx in 0..total_items {
        write_dir_header(&mut buf, 1);
        buf.extend_from_slice(&LANG_EN_US.to_le_bytes());
        let leaf_off = (leaf_table_start + idx * 16) as u32;
        buf.extend_from_slice(&leaf_off.to_le_bytes());
    }

    // Hojas `IMAGE_RESOURCE_DATA_ENTRY` + registro de relocalizaciones ADDR32NB
    let mut flat_idx = 0usize;
    for g in groups {
        for item in &g.items {
            relocs.push(buf.len() as u32);
            buf.extend_from_slice(&payload_offsets[flat_idx].to_le_bytes()); // OffsetToData (relocalizado a RVA)
            buf.extend_from_slice(&(item.data.len() as u32).to_le_bytes()); // Size
            buf.extend_from_slice(&65001u32.to_le_bytes()); // CodePage UTF-8
            buf.extend_from_slice(&0u32.to_le_bytes()); // Reserved
            flat_idx += 1;
        }
    }

    pad4(&mut buf);

    // Payloads binarios alineados a 4 bytes
    for g in groups {
        for item in &g.items {
            buf.extend_from_slice(&item.data);
            pad4(&mut buf);
        }
    }

    (buf, relocs)
}

fn write_dir_header(buf: &mut Vec<u8>, id_entries: u16) {
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    buf.extend_from_slice(&0u16.to_le_bytes()); // MajorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // MinorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // NumberOfNamedEntries
    buf.extend_from_slice(&id_entries.to_le_bytes()); // NumberOfIdEntries
}

fn wrap_rsrc_in_coff_object(
    rsrc: &[u8],
    relocs: &[u32],
    target_arch: &str,
) -> Result<Vec<u8>, String> {
    let (machine, reloc_type): (u16, u16) = match target_arch {
        "x86_64" => (0x8664, 0x0003), // IMAGE_FILE_MACHINE_AMD64, IMAGE_REL_AMD64_ADDR32NB
        "aarch64" => (0xAA64, 0x0002), // IMAGE_FILE_MACHINE_ARM64, IMAGE_REL_ARM64_ADDR32NB
        "x86" => (0x014C, 0x0007),    // IMAGE_FILE_MACHINE_I386, IMAGE_REL_I386_DIR32NB
        other => return Err(format!("arquitectura COFF no soportada: {other}")),
    };

    let raw_data_ptr = 20u32 + 40u32; // Header (20) + 1 SectionHeader (40)
    let relocs_ptr = raw_data_ptr + rsrc.len() as u32;
    let symtab_ptr = relocs_ptr + (relocs.len() as u32) * 10;

    let mut out = Vec::with_capacity((symtab_ptr as usize) + 18 + 4);

    // 1. IMAGE_FILE_HEADER (20 bytes)
    out.extend_from_slice(&machine.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    out.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    out.extend_from_slice(&symtab_ptr.to_le_bytes()); // PointerToSymbolTable
    out.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    out.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    out.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // 2. IMAGE_SECTION_HEADER `.rsrc` (40 bytes)
    out.extend_from_slice(b".rsrc\0\0\0");
    out.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    out.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    out.extend_from_slice(&(rsrc.len() as u32).to_le_bytes()); // SizeOfRawData
    out.extend_from_slice(&raw_data_ptr.to_le_bytes()); // PointerToRawData
    out.extend_from_slice(&relocs_ptr.to_le_bytes()); // PointerToRelocations
    out.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    out.extend_from_slice(&(relocs.len() as u16).to_le_bytes()); // NumberOfRelocations
    out.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    // IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ
    out.extend_from_slice(&0x4000_0040u32.to_le_bytes());

    // 3. Datos de `.rsrc`
    out.extend_from_slice(rsrc);

    // 4. Relocalizaciones COFF (10 bytes cada una)
    for &off in relocs {
        out.extend_from_slice(&off.to_le_bytes()); // VirtualAddress dentro de `.rsrc`
        out.extend_from_slice(&0u32.to_le_bytes()); // SymbolTableIndex = 0 (`.rsrc`)
        out.extend_from_slice(&reloc_type.to_le_bytes());
    }

    // 5. Tabla de símbolos COFF (1 símbolo de sección `.rsrc`, 18 bytes)
    out.extend_from_slice(b".rsrc\0\0\0");
    out.extend_from_slice(&0u32.to_le_bytes()); // Value
    out.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber (1-based)
    out.extend_from_slice(&0u16.to_le_bytes()); // Type
    out.push(3u8); // IMAGE_SYM_CLASS_STATIC
    out.push(0u8); // NumberOfAuxSymbols

    // 6. Tabla de cadenas COFF vacía (4 bytes indicando tamaño = 4)
    out.extend_from_slice(&4u32.to_le_bytes());

    Ok(out)
}

const fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn pad4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}
