// SPDX-License-Identifier: GPL-2.0-only
//! The part of ACPI's tables that the kernel needs to start: which CPUs there
//! are, where the I/O APIC is, how the old interrupt lines are connected to it,
//! and the registers for power-off. Linux counterparts:
//! `drivers/acpi/acpica/tbxfroot.c`, `tbutils.c`, and
//! `arch/x86/kernel/acpi/boot.c`. The layouts are in `include/acpi/actbl.h` and
//! `actbl2.h`.
//!
//! No byte code (AML) is run. The tables come from the firmware, so every
//! address, length and sum is checked. Nothing here uses the heap: it runs
//! before there is one.

use crate::cpumask::{CpuList, NR_CPUS};

/// Reads physical memory. It answers only for the ranges that the memory map
/// names. That is not only those for ACPI: some firmware keeps its tables in
/// "reserved" ranges.
pub trait PhysRead {
    /// Fills `out` from `pa`, or gives `None` if a byte of it is outside.
    fn read(&self, pa: u64, out: &mut [u8]) -> Option<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Acpi {
    /// The CPUs that can be used, each with its APIC ID. The boot CPU is the
    /// first.
    pub cpus: CpuList,
    /// The I/O APIC with the lowest interrupt numbers.
    pub io_apic: Option<IoApic>,
    /// How each of the 16 old (ISA) interrupt lines is connected, if not in the
    /// standard way.
    pub overrides: [Option<Override>; 16],
    /// The I/O ports of the power registers PM1a and PM1b; 0 if there is none.
    pub pm1a: u16,
    pub pm1b: u16,
    /// Where in the clock chip's memory the century is; 0 if it has none.
    pub century: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoApic {
    pub pa: u64,
    /// The number of its first line.
    pub gsi_base: u32,
}

/// The ISA line `source` arrives at the I/O APICs as line `gsi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Override {
    pub source: u8,
    pub gsi: u32,
    pub active_low: bool,
    pub level: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpiError {
    /// There is no memory to read at this address.
    Unreadable { pa: u64 },
    /// The root pointer has a wrong signature.
    NoRootPointer,
    /// The bytes of this table do not add up to 0.
    Checksum { table: [u8; 4] },
    /// This table is too short, or longer than any real one.
    Length { table: [u8; 4] },
    /// At this address there should be the list of tables, and is not.
    NoTableList { pa: u64 },
    /// An entry of the MADT has a wrong length.
    BadEntry { offset: u32 },
    /// This table is missing.
    Missing { table: [u8; 4] },
}

/// The size of `struct acpi_table_header` (`actbl.h:68-78`).
const HEADER: u32 = 36;
/// The size of `struct acpi_table_rsdp` (`actbl.h:105-115`), and of the part
/// that version 0 has.
const RSDP: usize = 36;
const RSDP_V0: usize = 20;
/// Our limit for one table. A MADT with 8192 CPUs has 128 KiB.
const MAX_TABLE: u32 = 1 << 20;
/// Where the entries of the MADT start (`actbl2.h:1258-1262`).
const MADT_ENTRIES: u32 = 44;
/// As much of the FADT as we read (`actbl.h:199-256`). Version 1 has 116 bytes.
const FADT: usize = 109;

/// Reads the tables. `rsdp` is the address of the root pointer, and
/// `boot_apic_id` is the CPU that runs this.
pub fn read_acpi(mem: &impl PhysRead, rsdp: u64, boot_apic_id: u32) -> Result<Acpi, AcpiError> {
    let list = TableList::open(mem, rsdp)?;
    let madt = list.find(mem, *b"APIC")?;
    let mut acpi = read_madt(mem, &madt, boot_apic_id)?;
    // Without a FADT the machine works; it can only not be switched off.
    match list.find(mem, *b"FACP") {
        Ok(fadt) => read_fadt(mem, &fadt, &mut acpi)?,
        Err(AcpiError::Missing { .. }) => {}
        Err(e) => return Err(e),
    }
    Ok(acpi)
}

/// A table whose length and sum are good.
struct Table {
    name: [u8; 4],
    pa: u64,
    len: u32,
}

impl Table {
    /// Checks the table at `pa`.
    fn open(mem: &impl PhysRead, pa: u64) -> Result<Table, AcpiError> {
        let header: [u8; 8] = read(mem, pa)?;
        let [n0, n1, n2, n3, l0, l1, l2, l3] = header;
        let table = Table { name: [n0, n1, n2, n3], pa, len: u32::from_le_bytes([l0, l1, l2, l3]) };
        if !(HEADER..=MAX_TABLE).contains(&table.len) {
            return Err(AcpiError::Length { table: table.name });
        }
        if sum(mem, pa, table.len)? != 0 {
            return Err(AcpiError::Checksum { table: table.name });
        }
        Ok(table)
    }

    /// The `N` bytes at `offset`, which must lie inside the table.
    fn read<const N: usize>(&self, mem: &impl PhysRead, offset: u32) -> Result<[u8; N], AcpiError> {
        if u64::from(offset) + N as u64 > u64::from(self.len) {
            return Err(AcpiError::Length { table: self.name });
        }
        read(mem, self.pa + u64::from(offset))
    }
}

/// The table that lists the others: the XSDT with 8 bytes for each, or the old
/// RSDT with 4.
struct TableList {
    table: Table,
    entry_size: u32,
}

impl TableList {
    /// Finds it from the root pointer (`acpi_tb_validate_rsdp`,
    /// `tbxfroot.c:59`; `acpi_tb_parse_root_table`, `tbutils.c:216`).
    fn open(mem: &impl PhysRead, rsdp: u64) -> Result<TableList, AcpiError> {
        let old: [u8; RSDP_V0] = read(mem, rsdp)?;
        if !old.starts_with(b"RSD PTR ") {
            return Err(AcpiError::NoRootPointer);
        }
        if add_up(&old) != 0 {
            return Err(AcpiError::Checksum { table: *b"RSDP" });
        }
        let revision = old[15];
        let mut root = u64::from(u32_at(&old, 16));
        let (mut name, mut entry_size) = (*b"RSDT", 4);
        if revision > 1 {
            let new: [u8; RSDP] = read(mem, rsdp)?;
            if add_up(&new) != 0 {
                return Err(AcpiError::Checksum { table: *b"RSDP" });
            }
            let xsdt = u64_at(&new, 24);
            if xsdt != 0 {
                (root, name, entry_size) = (xsdt, *b"XSDT", 8);
            }
        }
        let table = Table::open(mem, root)?;
        if table.name != name {
            return Err(AcpiError::NoTableList { pa: root });
        }
        Ok(TableList { table, entry_size })
    }

    /// The first table with this name. A list entry that points at nothing is
    /// skipped; only the wanted table must be good.
    fn find(&self, mem: &impl PhysRead, name: [u8; 4]) -> Result<Table, AcpiError> {
        let count = (self.table.len - HEADER) / self.entry_size;
        for i in 0..count {
            let offset = HEADER + i * self.entry_size;
            let pa = if self.entry_size == 8 {
                u64::from_le_bytes(self.table.read(mem, offset)?)
            } else {
                u64::from(u32::from_le_bytes(self.table.read(mem, offset)?))
            };
            if read::<4>(mem, pa) == Ok(name) {
                return Table::open(mem, pa);
            }
        }
        Err(AcpiError::Missing { table: name })
    }
}

/// The types of MADT entries that we read (`actbl2.h:1275-1285`).
const LOCAL_APIC: u8 = 0;
const IO_APIC: u8 = 1;
const INTERRUPT_OVERRIDE: u8 = 2;
const LOCAL_X2APIC: u8 = 9;

/// The CPU can be used (`ACPI_MADT_ENABLED`, `actbl2.h:1801`). One without it
/// could only be added while the system runs, which we do not support.
const ENABLED: u32 = 1;

/// The MADT: CPUs and interrupt controllers (`acpi_parse_lapic`,
/// `acpi_parse_x2apic`, `acpi_parse_ioapic` and `acpi_parse_int_src_ovr`,
/// `boot.c:180-560`).
fn read_madt(mem: &impl PhysRead, madt: &Table, boot_apic_id: u32) -> Result<Acpi, AcpiError> {
    let mut cpus = Cpus::new(boot_apic_id);
    let mut io_apic: Option<IoApic> = None;
    let mut overrides = [None; 16];
    let mut offset = MADT_ENTRIES;
    while offset < madt.len {
        let bad = AcpiError::BadEntry { offset };
        let [kind, len] = madt.read(mem, offset).map_err(|_| bad)?;
        let needed = match kind {
            LOCAL_APIC => 8,
            IO_APIC => 12,
            INTERRUPT_OVERRIDE => 10,
            LOCAL_X2APIC => 16,
            _ => 2,
        };
        // With a length of 0 this loop would never end.
        if len < needed || u32::from(len) > madt.len - offset {
            return Err(bad);
        }
        match kind {
            LOCAL_APIC => {
                let e: [u8; 8] = madt.read(mem, offset)?;
                // 0xff is no CPU, but "all of them".
                if e[3] != 0xff && u32_at(&e, 4) & ENABLED != 0 {
                    cpus.add(u32::from(e[3]));
                }
            }
            LOCAL_X2APIC => {
                let e: [u8; 16] = madt.read(mem, offset)?;
                if u32_at(&e, 4) != u32::MAX && u32_at(&e, 8) & ENABLED != 0 {
                    cpus.add(u32_at(&e, 4));
                }
            }
            IO_APIC => {
                let e: [u8; 12] = madt.read(mem, offset)?;
                let new = IoApic { pa: u64::from(u32_at(&e, 4)), gsi_base: u32_at(&e, 8) };
                if io_apic.is_none_or(|old| new.gsi_base < old.gsi_base) {
                    io_apic = Some(new);
                }
            }
            INTERRUPT_OVERRIDE => {
                let e: [u8; 10] = madt.read(mem, offset)?;
                let flags = u16::from_le_bytes([e[8], e[9]]);
                // Two bits each: 0 is "as the bus has it", which for ISA is
                // active high and edge, and 3 is the other way
                // (`actbl2.h:1806-1819`).
                let o = Override {
                    source: e[3],
                    gsi: u32_at(&e, 4),
                    active_low: flags & 3 == 3,
                    level: (flags >> 2) & 3 == 3,
                };
                // Bus 0 is ISA; there is no other.
                if let (0, Some(slot)) = (e[2], overrides.get_mut(usize::from(o.source))) {
                    *slot = Some(o);
                }
            }
            _ => {}
        }
        offset += u32::from(len);
    }
    Ok(Acpi { cpus: cpus.finish(), io_apic, overrides, pm1a: 0, pm1b: 0, century: 0 })
}

/// The CPUs found so far.
struct Cpus {
    list: CpuList,
    boot_is_listed: bool,
}

impl Cpus {
    fn new(boot: u32) -> Cpus {
        let mut list = CpuList { hwid: [0; NR_CPUS], len: 1 };
        list.hwid[0] = u64::from(boot);
        Cpus { list, boot_is_listed: false }
    }

    /// A CPU may be listed twice, as a local APIC and as an x2APIC.
    fn add(&mut self, apic_id: u32) {
        let hwid = u64::from(apic_id);
        if hwid == self.list.hwid[0] {
            self.boot_is_listed = true;
            return;
        }
        if self.list.hwid.iter().take(self.list.len).any(|&h| h == hwid) {
            return;
        }
        // The boot CPU may still follow, so go on when the list is full.
        if let Some(slot) = self.list.hwid.get_mut(self.list.len) {
            *slot = hwid;
            self.list.len += 1;
        }
    }

    /// A table that does not know the CPU we are on says nothing about the
    /// others either.
    fn finish(self) -> CpuList {
        if self.boot_is_listed {
            return self.list;
        }
        let mut hwid = [0; NR_CPUS];
        hwid[0] = self.list.hwid[0];
        CpuList { hwid, len: 1 }
    }
}

/// The FADT: the power registers and the clock's century byte.
fn read_fadt(mem: &impl PhysRead, fadt: &Table, acpi: &mut Acpi) -> Result<(), AcpiError> {
    let b: [u8; FADT] = fadt.read(mem, 0)?;
    // There are only 65,536 ports. A larger number is no port, so there is
    // none to use.
    let port = |at| u16::try_from(u32_at(&b, at)).unwrap_or(0);
    (acpi.pm1a, acpi.pm1b, acpi.century) = (port(64), port(68), b[108]);
    Ok(())
}

fn read<const N: usize>(mem: &impl PhysRead, pa: u64) -> Result<[u8; N], AcpiError> {
    let mut out = [0; N];
    mem.read(pa, &mut out).ok_or(AcpiError::Unreadable { pa })?;
    Ok(out)
}

fn add_up(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, &b| sum.wrapping_add(b))
}

/// The sum of the `len` bytes at `pa`. It is 0 for a good table
/// (`acpi_ut_checksum`).
fn sum(mem: &impl PhysRead, pa: u64, len: u32) -> Result<u8, AcpiError> {
    let mut buf = [0; 128];
    let (mut sum, mut at, mut left) = (0u8, pa, len as usize);
    while left > 0 {
        let n = left.min(buf.len());
        mem.read(at, &mut buf[..n]).ok_or(AcpiError::Unreadable { pa: at })?;
        sum = sum.wrapping_add(add_up(&buf[..n]));
        // The read was good, so its end is an address too.
        at = at.saturating_add(n as u64);
        left -= n;
    }
    Ok(sum)
}

/// The number at `at`. The callers stay inside their own arrays.
fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32_at(bytes, at)) | (u64::from(u32_at(bytes, at + 4)) << 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the test's memory starts.
    const BASE: u64 = 0xf_0000;
    const RSDP_PA: u64 = BASE;
    const LIST_PA: u64 = BASE + 0x100;
    const MADT_PA: u64 = BASE + 0x400;
    const FADT_PA: u64 = BASE + 0x800;
    const SIZE: usize = 0x1000;

    struct Mem(Vec<u8>);

    impl PhysRead for Mem {
        fn read(&self, pa: u64, out: &mut [u8]) -> Option<()> {
            let at = usize::try_from(pa.checked_sub(BASE)?).ok()?;
            out.copy_from_slice(self.0.get(at..at.checked_add(out.len())?)?);
            Some(())
        }
    }

    impl Mem {
        fn put(&mut self, pa: u64, bytes: &[u8]) {
            let at = (pa - BASE) as usize;
            self.0[at..at + bytes.len()].copy_from_slice(bytes);
        }
    }

    /// Sets the byte at `at` so that all bytes add up to 0.
    fn fix_sum(bytes: &mut [u8], at: usize) {
        bytes[at] = 0;
        bytes[at] = add_up(bytes).wrapping_neg();
    }

    fn table(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut t = name.to_vec();
        t.extend((HEADER + body.len() as u32).to_le_bytes());
        t.resize(HEADER as usize, 1);
        t.extend(body);
        fix_sum(&mut t, 9);
        t
    }

    fn root_pointer(revision: u8, rsdt: u32, xsdt: u64) -> Vec<u8> {
        let mut t = b"RSD PTR \0OAKAR ".to_vec();
        t.push(revision);
        t.extend(rsdt.to_le_bytes());
        t.extend(36_u32.to_le_bytes());
        t.extend(xsdt.to_le_bytes());
        t.extend([0; 4]);
        fix_sum(&mut t[..20], 8);
        fix_sum(&mut t, 32);
        t
    }

    fn lapic(id: u8, flags: u32) -> Vec<u8> {
        let mut e = vec![LOCAL_APIC, 8, id, id];
        e.extend(flags.to_le_bytes());
        e
    }

    fn x2apic(id: u32) -> Vec<u8> {
        let mut e = vec![LOCAL_X2APIC, 16, 0, 0];
        for word in [id, ENABLED, id] {
            e.extend(word.to_le_bytes());
        }
        e
    }

    fn io_apic(pa: u32, gsi_base: u32) -> Vec<u8> {
        let mut e = vec![IO_APIC, 12, 0, 0];
        e.extend(pa.to_le_bytes());
        e.extend(gsi_base.to_le_bytes());
        e
    }

    fn override_entry(source: u8, gsi: u32, flags: u16) -> Vec<u8> {
        let mut e = vec![INTERRUPT_OVERRIDE, 10, 0, source];
        e.extend(gsi.to_le_bytes());
        e.extend(flags.to_le_bytes());
        e
    }

    fn madt(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut body = vec![0; 8];
        body.extend(entries.concat());
        table(b"APIC", &body)
    }

    fn fadt(pm1a: u32, pm1b: u32) -> Vec<u8> {
        let mut body = vec![0; 116 - HEADER as usize];
        body[64 - 36..68 - 36].copy_from_slice(&pm1a.to_le_bytes());
        body[68 - 36..72 - 36].copy_from_slice(&pm1b.to_le_bytes());
        body[108 - 36] = 0x32;
        table(b"FACP", &body)
    }

    fn xsdt(tables: &[u64]) -> Vec<u8> {
        table(b"XSDT", &tables.iter().flat_map(|pa| pa.to_le_bytes()).collect::<Vec<_>>())
    }

    /// A machine with this MADT, a FADT and an XSDT.
    fn machine(madt: &[u8]) -> Mem {
        let mut mem = Mem(vec![0; SIZE]);
        mem.put(RSDP_PA, &root_pointer(2, 0, LIST_PA));
        mem.put(LIST_PA, &xsdt(&[FADT_PA, MADT_PA]));
        mem.put(MADT_PA, madt);
        mem.put(FADT_PA, &fadt(0x604, 0));
        mem
    }

    fn entries() -> Vec<Vec<u8>> {
        let mut e: Vec<_> = (0..4).map(|id| lapic(id, ENABLED)).collect();
        e.extend([lapic(4, 0), lapic(0xff, ENABLED), io_apic(0xfec0_0000, 0), override_entry(0, 2, 0)]);
        e.push(override_entry(9, 9, 0xd));
        // A type that we do not know.
        e.push(vec![4, 6, 0xff, 0, 0, 1]);
        e
    }

    fn cpus(mem: &Mem, boot: u32) -> Vec<u64> {
        let list = read_acpi(mem, RSDP_PA, boot).unwrap().cpus;
        assert!(list.hwid[list.len..].iter().all(|&h| h == 0));
        list.hwid[..list.len].to_vec()
    }

    #[test]
    fn a_whole_machine() {
        let acpi = read_acpi(&machine(&madt(&entries())), RSDP_PA, 0).unwrap();
        assert_eq!(acpi.cpus, CpuList { hwid: [0, 1, 2, 3, 0, 0, 0, 0], len: 4 }, "without the disabled one");
        assert_eq!(acpi.io_apic, Some(IoApic { pa: 0xfec0_0000, gsi_base: 0 }));
        let edge = Override { source: 0, gsi: 2, active_low: false, level: false };
        let level = Override { source: 9, gsi: 9, active_low: false, level: true };
        assert_eq!((acpi.overrides[0], acpi.overrides[9]), (Some(edge), Some(level)));
        assert_eq!(acpi.overrides.iter().flatten().count(), 2);
        assert_eq!((acpi.pm1a, acpi.pm1b, acpi.century), (0x604, 0, 0x32));
    }

    #[test]
    fn version_0_uses_the_rsdt() {
        let mut mem = machine(&madt(&entries()));
        // Version 0 ends after 20 bytes; what follows means nothing.
        let mut pointer = root_pointer(0, LIST_PA as u32, 0xdead_beef);
        pointer[32] ^= 0xff;
        mem.put(RSDP_PA, &pointer);
        let list: Vec<u8> = [MADT_PA as u32, FADT_PA as u32].iter().flat_map(|pa| pa.to_le_bytes()).collect();
        mem.put(LIST_PA, &table(b"RSDT", &list));
        let acpi = read_acpi(&mem, RSDP_PA, 0).unwrap();
        assert_eq!((acpi.cpus.len, acpi.pm1a), (4, 0x604));
    }

    #[test]
    fn x2apic_entries_count() {
        let mem = machine(&madt(&[lapic(0, ENABLED), x2apic(0), x2apic(0x1_0000), x2apic(u32::MAX)]));
        assert_eq!(cpus(&mem, 0), [0, 0x1_0000]);
    }

    #[test]
    fn the_boot_cpu_is_cpu_0() {
        let all: Vec<_> = (0..12).map(|id| lapic(id, ENABLED)).collect();
        let mem = machine(&madt(&all));
        assert_eq!(cpus(&mem, 11), [11, 0, 1, 2, 3, 4, 5, 6], "listed last; more than 8 are cut");
        assert_eq!(cpus(&mem, 77), [77], "a table that does not know the boot CPU");
    }

    #[test]
    fn the_first_io_apic_and_odd_overrides() {
        let mem = machine(&madt(&[
            lapic(0, ENABLED),
            io_apic(0xfec1_0000, 24),
            io_apic(0xfec0_0000, 0),
            override_entry(16, 20, 0),
            override_entry(5, 21, 0xf),
        ]));
        let acpi = read_acpi(&mem, RSDP_PA, 0).unwrap();
        assert_eq!(acpi.io_apic, Some(IoApic { pa: 0xfec0_0000, gsi_base: 0 }));
        let low = Override { source: 5, gsi: 21, active_low: true, level: true };
        assert_eq!(acpi.overrides.iter().flatten().collect::<Vec<_>>(), [&low], "line 16 is no ISA line");
    }

    #[test]
    fn wrong_sums() {
        let good = machine(&madt(&entries()));
        for (pa, name) in
            [(RSDP_PA + 10, b"RSDP"), (RSDP_PA + 34, b"RSDP"), (LIST_PA + 20, b"XSDT"), (MADT_PA + 20, b"APIC"), (FADT_PA + 20, b"FACP")]
        {
            let mut mem = Mem(good.0.clone());
            mem.0[(pa - BASE) as usize] ^= 1;
            assert_eq!(read_acpi(&mem, RSDP_PA, 0), Err(AcpiError::Checksum { table: *name }), "{pa:#x}");
        }
    }

    #[test]
    fn wrong_lengths() {
        // An entry with length 0, one that is too short, and one that goes past
        // the end of the table.
        for bad in [vec![4, 0], vec![LOCAL_APIC, 2], vec![4, 200, 0, 0], vec![4]] {
            let mem = machine(&madt(&[lapic(0, ENABLED), bad.clone()]));
            assert_eq!(read_acpi(&mem, RSDP_PA, 0), Err(AcpiError::BadEntry { offset: 52 }), "{bad:?}");
        }
        for len in [0, HEADER - 1, MAX_TABLE + 1, u32::MAX] {
            let mut mem = machine(&madt(&entries()));
            mem.put(MADT_PA + 4, &len.to_le_bytes());
            assert_eq!(read_acpi(&mem, RSDP_PA, 0), Err(AcpiError::Length { table: *b"APIC" }), "{len}");
        }
        // Past the end of memory.
        let mut mem = machine(&madt(&entries()));
        mem.put(MADT_PA + 4, &0x1_0000_u32.to_le_bytes());
        assert!(matches!(read_acpi(&mem, RSDP_PA, 0), Err(AcpiError::Unreadable { .. })));
        // A good sum, but no room for the registers.
        let mut mem = machine(&madt(&entries()));
        mem.put(FADT_PA, &table(b"FACP", &[0; 40]));
        assert_eq!(read_acpi(&mem, RSDP_PA, 0), Err(AcpiError::Length { table: *b"FACP" }));
        // A MADT that ends before its entries has no CPU, so only the boot CPU
        // is left.
        let mem = machine(&table(b"APIC", &[]));
        assert_eq!(cpus(&mem, 3), [3]);
    }

    #[test]
    fn bad_table_lists() {
        let mut mem = machine(&madt(&entries()));
        mem.put(LIST_PA, &xsdt(&[LIST_PA, LIST_PA]));
        assert_eq!(read_acpi(&mem, RSDP_PA, 0), Err(AcpiError::Missing { table: *b"APIC" }), "it lists only itself");
        // The root pointer names itself, or a table that is no list.
        mem.put(RSDP_PA, &root_pointer(2, 0, RSDP_PA));
        assert!(read_acpi(&mem, RSDP_PA, 0).is_err());
        mem.put(RSDP_PA, &root_pointer(2, 0, MADT_PA));
        assert_eq!(read_acpi(&mem, RSDP_PA, 0), Err(AcpiError::NoTableList { pa: MADT_PA }));
        // An entry that points at nothing is skipped.
        let mut mem = machine(&madt(&entries()));
        mem.put(LIST_PA, &xsdt(&[u64::MAX, 0, MADT_PA]));
        let acpi = read_acpi(&mem, RSDP_PA, 0).unwrap();
        assert_eq!((acpi.cpus.len, acpi.pm1a), (4, 0), "and without a FADT there is no power-off");
        assert_eq!(read_acpi(&mem, 0, 0), Err(AcpiError::Unreadable { pa: 0 }));
        assert_eq!(read_acpi(&mem, MADT_PA, 0), Err(AcpiError::NoRootPointer));
    }

    #[test]
    fn a_register_that_is_no_port() {
        let mut mem = machine(&madt(&entries()));
        mem.put(FADT_PA, &fadt(0x1_0604, 0x608));
        let acpi = read_acpi(&mem, RSDP_PA, 0).unwrap();
        assert_eq!((acpi.pm1a, acpi.pm1b), (0, 0x608));
    }
}
