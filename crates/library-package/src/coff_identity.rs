//! COFF identity for independently generated Rust allocator shims.
use object::{
    endian::LittleEndian as LE,
    pe,
    read::coff::{CoffFile, ImageSymbol},
};
use std::{collections::HashSet, mem::size_of, ops::Range};

/// GNU Windows Rust staticlibs use a terminal FILE auxiliary symbol for the
/// allocator's codegen-unit name. Ignore that name only: code, relocations,
/// symbol and string tables (other than the name), and all headers must match.
pub(crate) fn equivalent(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let Some(range) = file_name_range(left) else {
        return false;
    };
    left[..range.start] == right[..range.start]
        && left[range.end..] == right[range.end..]
        && is_file_name(&left[range.clone()])
        && is_file_name(&right[range])
}

fn is_file_name(bytes: &[u8]) -> bool {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    end > 0 && bytes[end..].iter().all(|&b| b == 0)
}

fn file_name_range(data: &[u8]) -> Option<Range<usize>> {
    // Limit this exception to regular AMD64 COFF with basic sections. Bigobj,
    // PE, debug sections, directives and COMDAT/extended relocations fail closed.
    let obj: CoffFile<'_> = CoffFile::parse(data).ok()?;
    let h = obj.coff_header();
    if h.machine.get(LE) != pe::IMAGE_FILE_MACHINE_AMD64
        || h.size_of_optional_header.get(LE) != 0
        || h.characteristics.get(LE) != 0
    {
        return None;
    }
    let sections = obj.coff_section_table();
    if sections.is_empty() || sections.len() > 3 {
        return None;
    }
    let sym_start = h.pointer_to_symbol_table.get(LE) as usize;
    let header_end = size_of::<pe::ImageFileHeader>().checked_add(
        sections
            .len()
            .checked_mul(size_of::<pe::ImageSectionHeader>())?,
    )?;
    let symbols = obj.coff_symbol_table();
    let sym_end = sym_start.checked_add(symbols.len().checked_mul(pe::IMAGE_SIZEOF_SYMBOL)?)?;
    if sym_start < header_end || sym_end > data.len() {
        return None;
    }
    let mut primary = HashSet::new();
    let mut name = None;
    for (index, symbol) in symbols.iter() {
        let count = usize::from(symbol.number_of_aux_symbols());
        let next = index.0.checked_add(1)?.checked_add(count)?;
        if next > symbols.len() {
            return None;
        }
        match symbol.storage_class() {
            pe::IMAGE_SYM_CLASS_FILE
                if name.is_none()
                    && next == symbols.len()
                    && count > 0
                    && symbol.name == *b".file\0\0\0"
                    && symbol.value() == 0
                    && symbol.section_number() == pe::IMAGE_SYM_DEBUG
                    && symbol.typ() == 0 =>
            {
                name = Some(
                    sym_start.checked_add((index.0 + 1).checked_mul(pe::IMAGE_SIZEOF_SYMBOL)?)?
                        ..sym_end,
                );
            }
            pe::IMAGE_SYM_CLASS_EXTERNAL if count == 0 => {
                primary.insert(index.0);
            }
            pe::IMAGE_SYM_CLASS_STATIC
                if count == 0
                    || (count == 1
                        && symbol.section_number() > 0
                        && symbols.aux_section(index).ok()?.selection == 0) =>
            {
                primary.insert(index.0);
            }
            _ => return None,
        }
    }
    // No data or relocations may overlap the symbol table, and no relocation
    // may address the FILE symbol or one of its auxiliary records.
    let in_prefix = |offset: usize, len: usize| {
        len == 0
            || (offset >= header_end && offset.checked_add(len).is_some_and(|n| n <= sym_start))
    };
    let mut seen = HashSet::new();
    for section in sections.iter() {
        let name = section.raw_name();
        if !seen.insert(name) {
            return None;
        }
        let expected = match name {
            b".text" => pe::IMAGE_SCN_CNT_CODE | pe::IMAGE_SCN_MEM_EXECUTE | pe::IMAGE_SCN_MEM_READ,
            b".data" => {
                pe::IMAGE_SCN_CNT_INITIALIZED_DATA
                    | pe::IMAGE_SCN_MEM_READ
                    | pe::IMAGE_SCN_MEM_WRITE
            }
            b".bss" => {
                pe::IMAGE_SCN_CNT_UNINITIALIZED_DATA
                    | pe::IMAGE_SCN_MEM_READ
                    | pe::IMAGE_SCN_MEM_WRITE
            }
            _ => return None,
        };
        if section.characteristics.get(LE) & !pe::IMAGE_SCN_ALIGN_MASK != expected
            || section.number_of_linenumbers.get(LE) != 0
            || section.pointer_to_linenumbers.get(LE) != 0
        {
            return None;
        }
        match section.coff_file_range() {
            Some((offset, len)) if !in_prefix(offset as usize, len as usize) => return None,
            None if section.pointer_to_raw_data.get(LE) != 0 => return None,
            _ => {}
        }
        let relocs = section.coff_relocations(data).ok()?;
        if !in_prefix(
            section.pointer_to_relocations.get(LE) as usize,
            relocs.len().checked_mul(size_of::<pe::ImageRelocation>())?,
        ) || relocs
            .iter()
            .any(|r| !primary.contains(&(r.symbol_table_index.get(LE) as usize)))
        {
            return None;
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::{
        Architecture, BinaryFormat, Endianness, RelocationFlags, SymbolFlags, SymbolKind,
        SymbolScope,
        write::{Object, Relocation, StandardSection, Symbol, SymbolSection},
    };

    fn shim(file: &str, instruction: u8, target: &str) -> Vec<u8> {
        let mut obj = Object::new(BinaryFormat::Coff, Architecture::X86_64, Endianness::Little);
        let text = obj.section_id(StandardSection::Text);
        obj.append_section_data(text, &[instruction; 8], 4);
        obj.add_symbol(Symbol {
            name: b"allocator".to_vec(),
            value: 0,
            size: 8,
            kind: SymbolKind::Text,
            scope: SymbolScope::Dynamic,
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
                addend: 0,
                flags: RelocationFlags::Coff {
                    typ: pe::IMAGE_REL_AMD64_REL32,
                },
            },
        )
        .unwrap();
        // Append a FILE symbol exactly as GNU rustc does, including its aux
        // entry, before the string table. The writer's FILE layout can differ.
        let mut data = obj.write().unwrap();
        let start = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
        let n = u32::from_le_bytes(data[12..16].try_into().unwrap());
        let end = start + n as usize * pe::IMAGE_SIZEOF_SYMBOL;
        let mut record = [0; pe::IMAGE_SIZEOF_SYMBOL * 2];
        record[..8].copy_from_slice(b".file\0\0\0");
        record[12..14].copy_from_slice(&(-2i16).to_le_bytes());
        record[16] = pe::IMAGE_SYM_CLASS_FILE;
        record[17] = 1;
        record[18..18 + file.len()].copy_from_slice(file.as_bytes());
        data.splice(end..end, record);
        data[12..16].copy_from_slice(&(n + 2).to_le_bytes());
        data
    }

    fn indexed_archive(obj: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut out = b"!<arch>\n".to_vec();
        let mut member = |name: &str, data: &[u8]| {
            writeln!(
                &mut out,
                "{name:<16}{:12}{:6}{:6}{:8}{:<10}`",
                0,
                0,
                0,
                644,
                data.len()
            )
            .unwrap();
            out.extend_from_slice(data);
            if data.len() % 2 != 0 {
                out.push(b'\n');
            }
        };
        let symbol = b"allocator";
        let len = 9 + symbol.len();
        let offset = 8 + 60 + len.next_multiple_of(2);
        let mut index = 1u32.to_be_bytes().to_vec();
        index.extend((offset as u32).to_be_bytes());
        index.extend(symbol);
        index.push(0);
        member("/", &index);
        member("shim.o/", obj);
        out
    }

    #[test]
    fn archive_duplicates_require_equivalent_native_definitions() {
        use crate::archive::{check_compatible, inspect};
        let first = indexed_archive(&shim("file1", 0, "target"));
        let second = indexed_archive(&shim("file2", 0, "target"));
        let changed = indexed_archive(&shim("file2", 1, "target"));
        let read = |a: &[u8]| inspect(a, "x86_64-pc-windows-gnu").unwrap();
        let a = read(&first);
        let b = read(&second);
        let c = read(&changed);
        let a = ("first", first.as_slice(), &a.strong);
        let b = ("second", second.as_slice(), &b.strong);
        let c = ("changed", changed.as_slice(), &c.strong);
        for inputs in [[a, b], [b, a]] {
            check_compatible(inputs).unwrap();
        }
        for inputs in [[a, c], [c, a]] {
            let error = check_compatible(inputs).unwrap_err();
            assert!(
                error.contains("conflicting strong native symbol allocator"),
                "{error}"
            );
        }
    }

    #[test]
    fn terminal_file_name_does_not_change_native_definition() {
        let a = shim("file1", 0, "target");
        let b = shim("file2", 0, "target");
        assert_ne!(a, b);
        assert!(equivalent(&a, &b));
        assert!(equivalent(&b, &a));
        assert!(!equivalent(&a, &shim("file2", 1, "target")));
        assert!(!equivalent(&a, &shim("file2", 0, "target_changed")));
    }

    #[test]
    fn file_auxiliary_bytes_must_not_be_referenced_or_overlap_sections() {
        let a = shim("file1", 0, "target");
        let range = file_name_range(&a).unwrap();
        let mut b = a.clone();
        b[range.start] = b'X';
        // Malicious objects with identical headers and a raw section pointing
        // at the FILE payload could otherwise differ in executable contents.
        let mut x = a.clone();
        let mut y = b.clone();
        for data in [&mut x, &mut y] {
            data[40..44].copy_from_slice(&(range.start as u32).to_le_bytes());
        }
        assert!(!equivalent(&x, &y));
        // A relocation to the file symbol (or its auxiliary record) must
        // likewise never acquire a special equivalence.
        let sym_start = u32::from_le_bytes(a[8..12].try_into().unwrap()) as usize;
        let aux = (range.start - sym_start) / pe::IMAGE_SIZEOF_SYMBOL;
        let reloc = u32::from_le_bytes(a[44..48].try_into().unwrap()) as usize;
        for idx in [aux - 1, aux] {
            let mut x = a.clone();
            let mut y = b.clone();
            for data in [&mut x, &mut y] {
                data[reloc + 4..reloc + 8].copy_from_slice(&(idx as u32).to_le_bytes());
            }
            assert!(!equivalent(&x, &y));
        }
    }
}
