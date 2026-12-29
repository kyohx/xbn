//! ELF identity for independently generated compiler support objects.
use object::{
    Endianness, Object, SectionIndex, elf,
    pod::bytes_of,
    read::elf::{ElfFile64, SectionHeader, Sym},
};

/// Rust's allocator shim differs between staticlibs in its local STT_FILE
/// name and the resulting offsets in the ELF name tables. Compare resolved
/// names instead of those offsets. All other symbol fields, headers, section
/// contents and relocation records must match. Restrict this exception to the
/// ordinary ELF64 relocatable layout; unknown section types fail closed.
pub(crate) fn equivalent(left: &[u8], right: &[u8]) -> bool {
    if left == right {
        return true;
    }
    compare(left, right).unwrap_or(false)
}

fn compare(left: &[u8], right: &[u8]) -> Option<bool> {
    let a = ElfFile64::<Endianness>::parse(left).ok()?;
    let b = ElfFile64::<Endianness>::parse(right).ok()?;
    let e = a.endian();
    let h = a.elf_header();
    if !a.is_little_endian()
        || !matches!(h.e_machine.get(e), elf::EM_AARCH64 | elf::EM_X86_64)
        || h.e_type.get(e) != elf::ET_REL
        || bytes_of(h) != bytes_of(b.elf_header())
        || !a.elf_program_headers().is_empty()
    {
        return Some(false);
    }
    let (sa, sb) = (a.elf_symbol_table(), b.elf_symbol_table());
    let (ta, tb) = (a.elf_section_table(), b.elf_section_table());
    let section_names = SectionIndex(h.e_shstrndx.get(e) as usize);
    let symtab = sa.section();
    let strings = sa.string_section();
    if section_names.0 == 0
        || strings.0 == 0
        || symtab.0 == 0
        || symtab != sb.section()
        || strings != sb.string_section()
        || sa.symbols().len() != sb.symbols().len()
        || ta.len() != tb.len()
    {
        return Some(false);
    }
    for idx in [section_names, strings] {
        let section = ta.section(idx).ok()?;
        if section.sh_type(e) != elf::SHT_STRTAB || section.sh_flags(e) != 0 {
            return Some(false);
        }
    }
    // Ignore local file names only, not any linkage/visibility/size or value.
    let mut renamed = std::collections::HashSet::new();
    for ((id, x), y) in sa.enumerate().zip(sb.iter()) {
        // The first four bytes of Elf64_Sym hold st_name, an offset.
        if bytes_of(x)[4..] != bytes_of(y)[4..] {
            return Some(false);
        }
        if sa.symbol_name(e, x).ok()? != sb.symbol_name(e, y).ok()? {
            if x.st_type() != elf::STT_FILE
                || x.st_bind() != elf::STB_LOCAL
                || x.st_shndx(e) != elf::SHN_ABS
                || x.st_value(e) != 0
                || x.st_size(e) != 0
            {
                return Some(false);
            }
            renamed.insert(id.0);
        }
    }
    for ((id, x), y) in ta.enumerate().zip(tb.iter()) {
        // Likewise Elf64_Shdr starts with the sh_name offset.
        if bytes_of(x)[4..] != bytes_of(y)[4..]
            || ta.section_name(e, x).ok()? != tb.section_name(e, y).ok()?
        {
            return Some(false);
        }
        match x.sh_type(e) {
            elf::SHT_STRTAB if id == section_names || id == strings => continue,
            elf::SHT_SYMTAB if id == symtab && x.sh_flags(e) == 0 => continue,
            elf::SHT_NULL | elf::SHT_PROGBITS | elf::SHT_NOBITS | elf::SHT_NOTE => {}
            // x86-64 uses its architecture-specific section type for the
            // unwind information. Like PROGBITS, compare its entire payload;
            // the following RELA check also retains its relocation records.
            elf::SHT_X86_64_UNWIND
                if h.e_machine.get(e) == elf::EM_X86_64
                    && ta.section_name(e, x).ok()? == b".eh_frame"
                    && x.sh_flags(e) == u64::from(elf::SHF_ALLOC) => {}
            elf::SHT_RELA => {
                let (entries, table) = x.rela(e, left).ok()??;
                if table != symtab
                    || entries
                        .iter()
                        .any(|r| renamed.contains(&(r.r_sym(e, false) as usize)))
                {
                    return Some(false);
                }
            }
            elf::SHT_REL => {
                let (entries, table) = x.rel(e, left).ok()??;
                if table != symtab
                    || entries
                        .iter()
                        .any(|r| renamed.contains(&(r.r_sym(e) as usize)))
                {
                    return Some(false);
                }
            }
            // Any extension that could interpret name offsets beyond the two
            // tables above requires the original byte-identical object.
            _ => return Some(false),
        }
        if x.data(e, left).ok()? != y.data(e, right).ok()? {
            return Some(false);
        }
    }
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::{
        Architecture, BinaryFormat, RelocationFlags, SymbolFlags, SymbolKind, SymbolScope,
        write::{Object as Writer, Relocation, StandardSection, Symbol, SymbolSection},
    };

    fn shim(
        arch: Architecture,
        file: &str,
        target: &str,
        instruction: u8,
        delta: i64,
        scope: SymbolScope,
    ) -> Vec<u8> {
        let mut obj = Writer::new(BinaryFormat::Elf, arch, Endianness::Little);
        obj.add_file_symbol(file.as_bytes().to_vec());
        let text = obj.section_id(StandardSection::Text);
        obj.append_section_data(text, &[instruction; 4], 4);
        obj.add_symbol(Symbol {
            name: b"allocator".to_vec(),
            value: 0,
            size: 4,
            kind: SymbolKind::Text,
            scope,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        let ident = obj.add_symbol(Symbol {
            name: target.as_bytes().to_vec(),
            value: 0,
            size: 0,
            kind: SymbolKind::Text,
            scope: SymbolScope::Unknown,
            weak: false,
            section: SymbolSection::Undefined,
            flags: SymbolFlags::None,
        });
        obj.add_relocation(
            text,
            Relocation {
                offset: 0,
                symbol: ident,
                addend: delta,
                flags: RelocationFlags::Elf {
                    r_type: if arch == Architecture::Aarch64 {
                        elf::R_AARCH64_JUMP26
                    } else {
                        elf::R_X86_64_PLT32
                    },
                },
            },
        )
        .unwrap();
        obj.write().unwrap()
    }

    #[test]
    fn local_file_name_is_irrelevant_but_code_relocations_names_and_binding_are_not() {
        for arch in [Architecture::X86_64, Architecture::Aarch64] {
            let a = shim(arch, "crate1", "global1", 1, 0, SymbolScope::Dynamic);
            let b = shim(arch, "crate2", "global1", 1, 0, SymbolScope::Dynamic);
            assert_ne!(a, b);
            assert!(equivalent(&a, &b));
            let code = shim(arch, "crate2", "global1", 2, 0, SymbolScope::Dynamic);
            let target = shim(arch, "crate2", "global2", 1, 0, SymbolScope::Dynamic);
            let relocation = shim(arch, "crate2", "global1", 1, 4, SymbolScope::Dynamic);
            let visibility = shim(arch, "crate2", "global1", 1, 0, SymbolScope::Linkage);
            for other in [&code, &target, &relocation, &visibility] {
                assert!(!equivalent(&a, other));
            }
        }
        let a = shim(
            Architecture::Aarch64,
            "crate1",
            "global1",
            1,
            0,
            SymbolScope::Dynamic,
        );
        let b = shim(
            Architecture::X86_64,
            "crate1",
            "global1",
            1,
            0,
            SymbolScope::Dynamic,
        );
        assert!(!equivalent(&a, &b));
    }

    #[test]
    fn x86_64_unwind_data_is_compared_without_ignoring_other_machine_sections() {
        let make = |arch, file: &str, name: &str, value, addend| {
            let mut obj = Writer::new(BinaryFormat::Elf, arch, Endianness::Little);
            obj.add_file_symbol(file.as_bytes().to_vec());
            let section = obj.add_section(
                vec![],
                name.as_bytes().to_vec(),
                object::SectionKind::Elf(elf::SHT_X86_64_UNWIND),
            );
            obj.section_mut(section).flags = object::SectionFlags::Elf {
                sh_flags: u64::from(elf::SHF_ALLOC),
            };
            obj.append_section_data(section, &[value; 8], 8);
            let target = obj.add_symbol(Symbol {
                name: b"target".to_vec(),
                value: 0,
                size: 0,
                kind: SymbolKind::Text,
                scope: SymbolScope::Unknown,
                weak: false,
                section: SymbolSection::Undefined,
                flags: SymbolFlags::None,
            });
            obj.add_relocation(
                section,
                Relocation {
                    offset: 0,
                    symbol: target,
                    addend,
                    flags: RelocationFlags::Elf {
                        r_type: if arch == Architecture::X86_64 {
                            elf::R_X86_64_PC32
                        } else {
                            elf::R_AARCH64_PREL32
                        },
                    },
                },
            )
            .unwrap();
            obj.write().unwrap()
        };
        let a = make(Architecture::X86_64, "file1", ".eh_frame", 1, 0);
        let b = make(Architecture::X86_64, "file2", ".eh_frame", 1, 0);
        assert_ne!(a, b);
        assert!(equivalent(&a, &b));
        assert!(!equivalent(
            &a,
            &make(Architecture::X86_64, "file2", ".eh_frame", 2, 0)
        ));
        assert!(!equivalent(
            &a,
            &make(Architecture::X86_64, "file2", ".eh_frame", 1, 4)
        ));
        for (arch, name) in [
            (Architecture::Aarch64, ".eh_frame"),
            (Architecture::X86_64, ".extension"),
        ] {
            let first = make(arch, "file1", name, 1, 0);
            let second = make(arch, "file2", name, 1, 0);
            assert!(!equivalent(&first, &second));
        }
    }
}
