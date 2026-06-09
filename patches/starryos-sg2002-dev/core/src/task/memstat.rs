use alloc::{format, string::String, vec::Vec};

use axerrno::AxResult;
use axhal::paging::MappingFlags;
use memory_addr::{MemoryAddr, PAGE_SIZE_4K, PageIter4K, VirtAddr};

use super::ProcessData;

/// Aggregated Linux-style memory statistics for one process.
#[derive(Debug, Clone, Default)]
pub struct ProcessMemStat {
    /// Total virtual memory size in bytes.
    pub vsize: usize,
    /// Resident memory size in bytes.
    pub resident: usize,
    /// Resident memory that appears to be shared in bytes.
    pub shared: usize,
    /// High-water resident memory size in bytes.
    pub high_water: usize,
    /// Executable mapping size in bytes.
    pub text: usize,
    /// Writable data mapping size in bytes.
    pub data: usize,
    /// Stack mapping size in bytes.
    pub stack: usize,
    /// First executable mapping address.
    pub start_code: usize,
    /// End of executable mappings.
    pub end_code: usize,
    /// First data mapping address.
    pub start_data: usize,
    /// End of data mappings.
    pub end_data: usize,
    /// Initial stack top address.
    pub start_stack: usize,
    /// Map entries used to render `/proc/[pid]/maps`.
    pub maps: Vec<ProcessMapEntry>,
}

/// One line worth of data for `/proc/[pid]/maps`.
#[derive(Debug, Clone)]
pub struct ProcessMapEntry {
    /// Start virtual address.
    pub start: usize,
    /// End virtual address.
    pub end: usize,
    /// Mapping permission flags.
    pub flags: MappingFlags,
    /// File offset, currently zero for anonymous approximations.
    pub offset: usize,
    /// Optional Linux-style mapping name.
    pub name: String,
}

impl ProcessMemStat {
    /// Collects a process memory snapshot from its address space.
    pub fn collect(proc_data: &ProcessData) -> AxResult<Self> {
        let aspace = proc_data.aspace.lock();
        let heap_top = proc_data.get_heap_top();
        let mut stat = ProcessMemStat::default();
        let mut resident_pages = Vec::new();

        aspace.for_each_area(|area| {
            let start = area.start.as_usize();
            let end = area.end.as_usize();
            let size = end - start;
            stat.vsize += size;

            let resident = resident_bytes(&aspace, area.start, area.end, &mut resident_pages);
            stat.resident += resident;

            if area.flags.contains(MappingFlags::EXECUTE) {
                stat.text += size;
                stat.start_code = min_non_zero(stat.start_code, start);
                stat.end_code = stat.end_code.max(end);
            } else if is_stack_area(start, end) {
                stat.stack += size;
                stat.start_stack = stat.start_stack.max(end);
            } else if is_heap_area(start, end, heap_top) || area.flags.contains(MappingFlags::WRITE)
            {
                stat.data += size;
                stat.start_data = min_non_zero(stat.start_data, start);
                stat.end_data = stat.end_data.max(end);
            }

            stat.maps.push(ProcessMapEntry {
                start,
                end,
                flags: area.flags,
                offset: 0,
                name: map_name(start, end, heap_top),
            });
        });

        resident_pages.sort_unstable();
        let mut duplicated_pages = 0usize;
        let mut i = 0;
        while i < resident_pages.len() {
            let mut j = i + 1;
            while j < resident_pages.len() && resident_pages[j] == resident_pages[i] {
                j += 1;
            }
            if j - i > 1 {
                duplicated_pages += j - i;
            }
            i = j;
        }
        stat.shared = duplicated_pages * PAGE_SIZE_4K;
        stat.high_water = proc_data.update_rss_high_water(stat.resident);

        Ok(stat)
    }

    /// Formats the seven Linux `/proc/[pid]/statm` fields.
    pub fn statm_line(&self) -> String {
        format!(
            "{} {} {} {} 0 {} 0\n",
            pages(self.vsize),
            pages(self.resident),
            pages(self.shared),
            pages(self.text),
            pages(self.data + self.stack)
        )
    }

    /// Formats Linux-style `/proc/[pid]/maps` lines.
    pub fn maps_text(&self) -> String {
        let mut out = String::new();
        for map in &self.maps {
            out.push_str(&format!(
                "{:08x}-{:08x} {} {:08x} 00:00 0",
                map.start,
                map.end,
                map_perms(map.flags),
                map.offset
            ));
            if !map.name.is_empty() {
                out.push_str("          ");
                out.push_str(&map.name);
            }
            out.push('\n');
        }
        out
    }
}

fn resident_bytes(
    aspace: &axmm::AddrSpace,
    start: VirtAddr,
    end: VirtAddr,
    resident_pages: &mut Vec<usize>,
) -> usize {
    let mut bytes = 0;
    if let Some(iter) = PageIter4K::new(start.align_down_4k(), end.align_up_4k()) {
        for vaddr in iter {
            if let Ok((paddr, ..)) = aspace.page_table().query(vaddr) {
                bytes += PAGE_SIZE_4K;
                resident_pages.push(paddr.as_usize());
            }
        }
    }
    bytes
}

fn is_heap_area(start: usize, end: usize, heap_top: usize) -> bool {
    let heap_base = crate::config::USER_HEAP_BASE;
    start < heap_top && end > heap_base
}

fn is_stack_area(start: usize, end: usize) -> bool {
    let stack_start = crate::config::USER_STACK_TOP - crate::config::USER_STACK_SIZE;
    start < crate::config::USER_STACK_TOP && end > stack_start
}

fn map_name(start: usize, end: usize, heap_top: usize) -> String {
    if is_heap_area(start, end, heap_top) {
        "[heap]".into()
    } else if is_stack_area(start, end) {
        "[stack]".into()
    } else if start <= crate::config::SIGNAL_TRAMPOLINE && end > crate::config::SIGNAL_TRAMPOLINE {
        "[vdso]".into()
    } else {
        String::new()
    }
}

fn min_non_zero(old: usize, new: usize) -> usize {
    if old == 0 { new } else { old.min(new) }
}

fn pages(bytes: usize) -> usize {
    bytes.div_ceil(PAGE_SIZE_4K)
}

fn map_perms(flags: MappingFlags) -> String {
    let r = if flags.contains(MappingFlags::READ) {
        'r'
    } else {
        '-'
    };
    let w = if flags.contains(MappingFlags::WRITE) {
        'w'
    } else {
        '-'
    };
    let x = if flags.contains(MappingFlags::EXECUTE) {
        'x'
    } else {
        '-'
    };
    format!("{r}{w}{x}p")
}
