//! Whether a speech model still fits into the memory of the computer.
//!
//! A model that is loaded into a full memory does not fail. It makes the system squeeze and swap everything else,
//! and the computer stands still, with the call that is being recorded. So Echo asks before it loads one, and says
//! no in words. [`read`] asks the system, and [`Memory::verdict`] is the rule, which is plain arithmetic and is
//! tested with made-up computers.
//!
//! `cargo run -p echo-keys --example keys` prints the reading of this computer and the verdict for Echo's model.
//!
//! # How much a model needs
//!
//! The README of whisper.cpp (github.com/ggml-org/whisper.cpp, "Memory usage") gives the size of a model on disk and
//! the memory that it takes: tiny 75 MiB and about 273 MB, base 142 MiB and 388 MB, small 466 MiB and 852 MB,
//! medium 1.5 GiB and 2.1 GB, large 2.9 GiB and 3.9 GB. [`needed`] is a quarter more than the file and 300 MiB on
//! top, which is at or above every row, and within an eighth of the two largest. The table has no row for
//! large-v3-turbo. Its file has 1.5 GiB, like medium, and the rule says 2.2 GiB.
//!
//! # What a system tells
//!
//! Two numbers are taken from each system, and they mean the same on both.
//!
//! - **Ready** is what a program can have at once, without anything being squeezed or written to disk first. Windows
//!   has the number: `ullAvailPhys`, "the amount of physical memory that can be immediately reused without having to
//!   write its contents to disk first". On a Mac it is the pages that are free, that hold files, and that their
//!   owners have given up for the taking, as Activity Monitor counts "Cached Files" among what is not used.
//! - **The limit** is the most that a program can take before the system is in trouble. On Windows it is what is
//!   ready, and no more than may still be committed (`ullAvailPageFile`): a model that does not fit pushes other
//!   programs to disk. A Mac squeezes them instead, and its kernel says when that has gone too far
//!   (`doc/vm/memorystatus_notify.md` in Apple's xnu): of all memory that is not wired down, the part that is not
//!   compressed has to stay above a half, or the system warns, and above 1.2 times 0.29, or it is critical. The
//!   limit is what takes a Mac to the second mark, if memory shrinks to a half when it is compressed, and no more
//!   than other programs have to be squeezed.
//!
//! A Mac also says which state it is in now (`kern.memorystatus_vm_pressure_level`), and that is believed first.
//!
//! The `sysinfo` crate was looked at and is not used. Its "available memory" on a Mac (version 0.40) is every page
//! that is not wired down or compressed, the ones that programs are using included. That is the kernel's measure for
//! its own warning, not what a program can still have: by it a Mac of 24 GB had 9.4 GB available while it was at
//! "warning" with 9.9 GB in the compressor. On Windows it is `ullAvailPhys`, without the number about what may be
//! committed.
//!
//! # The verdict
//!
//! - **No**: the system is in a critical state, or the model needs more than the limit.
//! - **Tight**: the system warns already, or less than a tenth of all memory would stay ready after the model has
//!   taken its part. A tenth is the middle of the three marks at which the kernel of a Mac begins to end programs,
//!   which the same document gives as "on the order of 5%/10%/15%". The model can be loaded, and the user should
//!   know that it may be slow.
//! - **Fine** otherwise.

use anyhow::Result;

use crate::system;

const MIB: u64 = 1024 * 1024;

/// The memory of the computer at one moment, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    /// All that is built in.
    pub total: u64,
    /// What a program can have at once, without anything being squeezed or written to disk first.
    pub ready: u64,
    /// What a program can have at most before the system is in trouble. Never less than `ready` on a Mac.
    pub limit: u64,
    pub pressure: Pressure,
}

/// The state that the system says it is in. Windows has no such word, and is always `Normal` here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressure {
    Normal,
    /// The system has begun to squeeze and swap.
    Warning,
    /// Expect everything to be slow.
    Critical,
}

/// Whether a model should be loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Fine,
    /// It can be loaded, and the computer may be slow while it is.
    Tight,
    /// It should not be loaded now.
    No,
}

/// Asks the system. Takes no time worth mentioning, changes nothing and needs no permission.
pub fn read() -> Result<Memory> {
    system::memory()
}

/// The memory that whisper.cpp takes for a model whose file has `model` bytes: see the head of this file.
pub fn needed(model: u64) -> u64 {
    model.saturating_add(model / 4).saturating_add(300 * MIB)
}

impl Memory {
    /// Whether a model whose file has `model` bytes should be loaded now.
    pub fn verdict(&self, model: u64) -> Verdict {
        let needed = needed(model);
        if self.pressure == Pressure::Critical || needed > self.limit {
            return Verdict::No;
        }
        let spare = self.total / 10;
        if self.pressure == Pressure::Warning || needed.saturating_add(spare) > self.ready {
            return Verdict::Tight;
        }
        Verdict::Fine
    }
}

/// What the kernel of a Mac counts, in pages (`host_statistics64` with `HOST_VM_INFO64`).
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pages {
    /// Bytes in a page.
    pub size: u64,
    /// Free, with the ones that were read ahead of need. The tool `vm_stat` shows the two apart.
    pub free: u64,
    pub active: u64,
    pub inactive: u64,
    /// Pages that hold files.
    pub file_backed: u64,
    /// Pages that their owners have given up for the taking.
    pub purgeable: u64,
    /// Pages that the compressor fills with what it has squeezed.
    pub compressor: u64,
}

/// The reading of a Mac. `level` is what the kernel says about its state: 1 is normal, 2 a warning, 4 critical.
/// Without it the state is worked out from the pages, by the marks of the kernel.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mac(total: u64, pages: &Pages, level: Option<i32>) -> Memory {
    // Thousandths: the system warns below a half, and is critical below 1.2 times 0.29.
    const WARNING: u64 = 500;
    const CRITICAL: u64 = 348;
    // What the kernel calls available and not compressed, and that together with what the compressor holds.
    let open = pages.active + pages.inactive + pages.free;
    let pool = open + pages.compressor;
    let mark = |thousandths: u64| pool * thousandths / 1000;
    let pressure = match level {
        Some(1) => Pressure::Normal,
        Some(2) => Pressure::Warning,
        Some(4) => Pressure::Critical,
        _ if open < mark(CRITICAL) => Pressure::Critical,
        _ if open < mark(WARNING) => Pressure::Warning,
        _ => Pressure::Normal,
    };
    let ready = pages.free + pages.file_backed + pages.purgeable;
    // Beyond what is ready, every page for the model is made by squeezing two pages of other programs into one.
    // That takes one page out of what is open, and the kernel is critical when too few are left. And other
    // programs have only so many pages to squeeze: what is open and not ready.
    let squeezed = open.saturating_sub(mark(CRITICAL)).min(open.saturating_sub(ready) / 2);
    Memory { total, ready: ready * pages.size, limit: (ready + squeezed) * pages.size, pressure }
}

/// The reading of Windows, from `GlobalMemoryStatusEx`: all memory, what is available, and what this program may
/// still commit.
#[cfg(any(windows, test))]
pub(crate) fn windows(total: u64, available: u64, may_commit: u64) -> Memory {
    Memory { total, ready: available, limit: available.min(may_commit), pressure: Pressure::Normal }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;
    const MB: u64 = 1_000_000;
    /// The file of large-v3-turbo, the model that Echo ships with.
    const TURBO: u64 = 1_624_555_275;

    fn gib(count: f64) -> u64 {
        (count * GIB as f64) as u64
    }

    /// A Mac with pages of 16 KB, told in GiB: what is free, what programs hold, what holds files, and what the
    /// compressor holds. Half of the programs' memory is in use and half of it is not, which changes nothing.
    fn a_mac(total: f64, free: f64, programs: f64, files: f64, compressor: f64) -> (u64, Pages) {
        const PAGE: u64 = 16_384;
        let pages = |count: f64| gib(count) / PAGE;
        let held = pages(programs) + pages(files);
        let counted = Pages {
            size: PAGE,
            free: pages(free),
            active: held / 2,
            inactive: held - held / 2,
            file_backed: pages(files),
            purgeable: 0,
            compressor: pages(compressor),
        };
        (gib(total), counted)
    }

    #[test]
    fn the_rule_asks_for_what_whisper_cpp_says_a_model_takes_and_not_for_much_more() {
        // The table of its README: the file in MiB, the memory in MB.
        let table = [(75, 273), (142, 388), (466, 852), (1536, 2100), (2970, 3900)];
        for (file, memory) in table {
            let (asked, said) = (needed(file * MIB), memory * MB);
            assert!(asked >= said, "a model of {file} MiB takes {memory} MB, and the rule says {asked}");
            assert!(asked <= said * 8 / 5, "{file} MiB: {asked} is far more than {memory} MB");
        }
        // The two large ones are met within an eighth, and they are the ones that matter.
        assert!(needed(1536 * MIB) <= 2100 * MB * 9 / 8 && needed(2970 * MIB) <= 3900 * MB * 9 / 8);
        // The model of Echo: its file is as large as the one of medium, and so is what it is given.
        assert_eq!(needed(TURBO), 2_345_266_893);
        assert_eq!(needed(0), 300 * MIB, "even no model at all is a program");
        assert_eq!(needed(u64::MAX), u64::MAX, "a size that makes no sense is no reason to fall over");
    }

    #[test]
    fn a_calm_computer_with_room_says_fine() {
        // A Mac of 16 GiB: half a GiB free, 7 with programs, 3.5 with files, 2 in the compressor.
        let (total, pages) = a_mac(16.0, 0.5, 7.0, 3.5, 2.0);
        let memory = mac(total, &pages, Some(1));
        assert_eq!(memory.pressure, Pressure::Normal);
        assert_eq!(memory.ready, gib(4.0));
        assert_eq!(memory.verdict(TURBO), Verdict::Fine);
        // Windows with 16 GiB, of which 9 are available.
        assert_eq!(windows(16 * GIB, 9 * GIB, 20 * GIB).verdict(TURBO), Verdict::Fine);
        // A small model is fine where a large one is not.
        let small = windows(8 * GIB, 2 * GIB, 6 * GIB);
        assert_eq!((small.verdict(466 * MIB), small.verdict(TURBO)), (Verdict::Fine, Verdict::No));
    }

    #[test]
    fn a_model_that_only_fits_by_squeezing_other_programs_is_tight() {
        // A Mac of 8 GiB with a browser and a call: 0.25 free, 3 with programs, 1.25 with files, 1.5 compressed.
        let (total, pages) = a_mac(8.0, 0.25, 3.0, 1.25, 1.5);
        let memory = mac(total, &pages, Some(1));
        assert_eq!(memory.ready, gib(1.5));
        assert!(needed(TURBO) > memory.ready && needed(TURBO) < memory.limit, "{memory:?}");
        assert_eq!(memory.verdict(TURBO), Verdict::Tight);
        // Windows with 8 GiB and 2.75 available: the model fits, and less than a tenth would be left.
        assert_eq!(windows(8 * GIB, 11 * GIB / 4, 6 * GIB).verdict(TURBO), Verdict::Tight);
    }

    #[test]
    fn a_model_that_would_take_the_system_into_trouble_is_refused() {
        // A Mac of 8 GiB that is squeezing already: 2.5 open, 3.5 in the compressor.
        let (total, pages) = a_mac(8.0, 0.125, 1.75, 0.625, 3.5);
        let memory = mac(total, &pages, Some(2));
        assert_eq!(memory.pressure, Pressure::Warning);
        assert!(memory.limit < needed(TURBO), "{memory:?}");
        assert_eq!(memory.verdict(TURBO), Verdict::No);
        // The small model would still go in, and is tight because the system warns.
        assert_eq!(memory.verdict(142 * MIB), Verdict::Tight);
        // Windows: 2 GiB are available, and the model needs more.
        assert_eq!(windows(8 * GIB, 2 * GIB, 6 * GIB).verdict(TURBO), Verdict::No);
        // Windows with memory to spare and nothing left to commit: the model could not even be asked for.
        assert_eq!(windows(32 * GIB, 12 * GIB, GIB).verdict(TURBO), Verdict::No);
    }

    #[test]
    fn what_the_system_says_about_its_own_state_counts_before_the_numbers() {
        let roomy = Memory { total: 64 * GIB, ready: 30 * GIB, limit: 40 * GIB, pressure: Pressure::Normal };
        assert_eq!(roomy.verdict(TURBO), Verdict::Fine);
        assert_eq!(Memory { pressure: Pressure::Warning, ..roomy }.verdict(TURBO), Verdict::Tight);
        assert_eq!(Memory { pressure: Pressure::Critical, ..roomy }.verdict(TURBO), Verdict::No);
        assert_eq!(Memory { pressure: Pressure::Critical, ..roomy }.verdict(0), Verdict::No);
    }

    #[test]
    fn the_marks_between_fine_tight_and_no_are_where_the_rule_puts_them() {
        let needed = needed(TURBO);
        let memory = |ready, limit| Memory { total: 10 * GIB, ready, limit, pressure: Pressure::Normal };
        // A tenth of all memory, which is a GiB here, stays ready: fine. One byte less: tight.
        assert_eq!(memory(needed + GIB, needed + GIB).verdict(TURBO), Verdict::Fine);
        assert_eq!(memory(needed + GIB - 1, needed + GIB).verdict(TURBO), Verdict::Tight);
        // Exactly what the limit allows: tight. One byte less of a limit: no.
        assert_eq!(memory(0, needed).verdict(TURBO), Verdict::Tight);
        assert_eq!(memory(0, needed - 1).verdict(TURBO), Verdict::No);
    }

    #[test]
    fn the_reading_of_a_mac_is_made_from_the_pages_that_its_kernel_counts() {
        // A Mac of 24 GiB a few minutes after its start, as `vm_stat` printed it: 5247 pages free and 1555 read
        // ahead, 284656 active, 281973 inactive, 210962 with files, 16 given up, 604417 in the compressor.
        let pages = Pages {
            size: 16_384,
            free: 5_247 + 1_555,
            active: 284_656,
            inactive: 281_973,
            file_backed: 210_962,
            purgeable: 16,
            compressor: 604_417,
        };
        let total = 25_769_803_776;
        let memory = mac(total, &pages, Some(2));
        // 217780 pages are ready: 3.3 GiB.
        assert_eq!(memory.ready, 217_780 * 16_384);
        // 573431 pages are open out of 1177848, and 409891 have to stay open: 163540 can go to the compressor.
        assert_eq!(memory.limit, (217_780 + 163_540) * 16_384);
        assert_eq!((memory.total, memory.pressure), (total, Pressure::Warning));
        // The model would fit, and the system warns: 9.9 GiB are compressed already.
        assert_eq!(memory.verdict(TURBO), Verdict::Tight);
        // The kernel of that Mac said "warning", and its marks say the same of these pages: 48.7 % are open.
        assert_eq!(mac(total, &pages, None).pressure, Pressure::Warning);
        // What the kernel says counts, also when the pages look better or worse a moment later.
        assert_eq!(mac(total, &pages, Some(1)).pressure, Pressure::Normal);
        assert_eq!(mac(total, &pages, Some(4)).pressure, Pressure::Critical);
        assert_eq!(mac(total, &pages, Some(4)).verdict(75 * MIB), Verdict::No);
    }

    #[test]
    fn without_a_word_from_the_kernel_its_own_marks_tell_the_state_of_a_mac() {
        let state = |open: u64, compressor: u64| {
            let pages = Pages { size: 16_384, active: open, compressor, ..Pages::default() };
            mac(16 * GIB, &pages, None).pressure
        };
        // A half is open: normal. A page less: a warning.
        assert_eq!(state(500_000, 500_000), Pressure::Normal);
        assert_eq!(state(499_999, 500_001), Pressure::Warning);
        // 34.8 % are open: still a warning. A page less: critical.
        assert_eq!(state(348_000, 652_000), Pressure::Warning);
        assert_eq!(state(347_999, 652_001), Pressure::Critical);
        // A number that the kernel has never said is not believed either.
        let pages = Pages { size: 16_384, active: 100, compressor: 900, ..Pages::default() };
        assert_eq!(mac(16 * GIB, &pages, Some(3)).pressure, Pressure::Critical);
        // A computer that tells nothing at all has nothing ready, and no model is loaded on a guess.
        let nothing = mac(0, &Pages::default(), None);
        assert_eq!((nothing.ready, nothing.limit, nothing.verdict(TURBO)), (0, 0, Verdict::No));
    }

    #[test]
    fn a_mac_whose_memory_holds_mostly_files_cannot_squeeze_more_than_its_programs_have() {
        // 16 GiB: 9 with files, 1 with programs, 2 in the compressor. The kernel would allow 5.8 GiB more to be
        // squeezed, and there is 1 GiB to squeeze, which makes room for half a GiB.
        let (total, pages) = a_mac(16.0, 0.0, 1.0, 9.0, 2.0);
        let memory = mac(total, &pages, Some(1));
        assert_eq!((memory.ready, memory.limit), (gib(9.0), gib(9.5)));
        assert!(memory.limit <= total);
    }

    #[test]
    fn a_mac_that_is_critical_already_has_no_more_room_than_what_is_ready() {
        // 30 % are open, which is below the mark. Nothing more can be squeezed.
        let pages = Pages { size: 16_384, free: 10_000, active: 290_000, compressor: 700_000, ..Pages::default() };
        let memory = mac(16 * GIB, &pages, None);
        assert_eq!(memory.pressure, Pressure::Critical);
        assert_eq!(memory.limit, memory.ready);
        assert_eq!(memory.ready, 10_000 * 16_384);
    }

    #[test]
    fn on_windows_what_may_still_be_committed_limits_what_is_ready() {
        let memory = windows(16 * GIB, 6 * GIB, 4 * GIB);
        assert_eq!((memory.ready, memory.limit, memory.pressure), (6 * GIB, 4 * GIB, Pressure::Normal));
        assert_eq!(windows(16 * GIB, 6 * GIB, 40 * GIB).limit, 6 * GIB);
    }
}
