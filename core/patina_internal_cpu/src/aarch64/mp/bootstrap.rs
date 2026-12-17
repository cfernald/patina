//! PSCI secondary-entry environment and terminal AP failure reporting.
//!
//! ## License
//!
//! Copyright (c) Microsoft Corporation.
//!
//! SPDX-License-Identifier: Apache-2.0
//!

#![cfg_attr(coverage, coverage(off))]

use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};

use patina::{
    arch::{
        aarch64::{AArch64El, get_current_el},
        flush_data_cache,
    },
    bit,
    error::EfiError,
    pi::protocol::cpu_arch::CpuFlushType,
    read_sysreg,
};

use super::ApContext;

const CURRENT_EL_EL1: u64 = bit!(2);
const CURRENT_EL_EL2: u64 = bit!(3);
const HCR_EL2_E2H: u64 = bit!(34);
const CPTR_EL2_TFP: u64 = bit!(10);
const CPACR_EL1_FPEN_FULL_ACCESS: u64 = bit!(20) | bit!(21);

#[cfg(target_os = "uefi")]
#[repr(u64)]
pub(super) enum FailureReason {
    Exception = 1,
    StartRejected = 2,
    CpuOffReturned = 3,
}

/// Register state consumed before entering Rust on an AP.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(super) struct CpuState {
    pub stack_top: u64,
    pub exception_level: u64,
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub tcr: u64,
    pub mair: u64,
    pub sctlr: u64,
    pub hcr: u64,
    pub cpacr: u64,
    pub cptr: u64,
}

#[repr(C)]
struct Failure {
    state: AtomicU64,
    reason: AtomicU64,
    mpidr: AtomicU64,
    esr: AtomicU64,
    far: AtomicU64,
}

static FAILURE: Failure = Failure {
    state: AtomicU64::new(0),
    reason: AtomicU64::new(0),
    mpidr: AtomicU64::new(0),
    esr: AtomicU64::new(0),
    far: AtomicU64::new(0),
};

#[cfg(target_os = "uefi")]
mod hardware {
    use super::super::ap_main;
    use super::{CpuState, FAILURE};

    core::arch::global_asm!(
        include_str!("entry.asm"),
        stack = const core::mem::offset_of!(CpuState, stack_top),
        el = const core::mem::offset_of!(CpuState, exception_level),
        ttbr0 = const core::mem::offset_of!(CpuState, ttbr0),
        ttbr1 = const core::mem::offset_of!(CpuState, ttbr1),
        tcr = const core::mem::offset_of!(CpuState, tcr),
        mair = const core::mem::offset_of!(CpuState, mair),
        sctlr = const core::mem::offset_of!(CpuState, sctlr),
        hcr = const core::mem::offset_of!(CpuState, hcr),
        cpacr = const core::mem::offset_of!(CpuState, cpacr),
        cptr = const core::mem::offset_of!(CpuState, cptr),
        failure_exception = const super::FailureReason::Exception as u64,
        failure = sym FAILURE,
        main = sym ap_main,
    );

    unsafe extern "efiapi" {
        pub(super) fn patina_arm_ap_start();
        pub(super) fn patina_arm_ap_fail(reason: u64) -> !;
        pub(super) static patina_arm_ap_end: u8;
    }
}

impl CpuState {
    pub(super) fn capture() -> Result<Self, EfiError> {
        let mut state = Self::default();
        match get_current_el() {
            AArch64El::EL1 => {
                state.exception_level = CURRENT_EL_EL1;
                state.ttbr0 = read_sysreg!(TTBR0_EL1);
                state.ttbr1 = read_sysreg!(TTBR1_EL1);
                state.tcr = read_sysreg!(TCR_EL1);
                state.mair = read_sysreg!(MAIR_EL1);
                state.sctlr = read_sysreg!(SCTLR_EL1);
            }
            AArch64El::EL2 => {
                state.exception_level = CURRENT_EL_EL2;
                state.hcr = read_sysreg!(HCR_EL2);
                if state.hcr & HCR_EL2_E2H != 0 {
                    log::error!("AArch64 MP bootstrap does not support an EL2 host using VHE");
                    return Err(EfiError::Unsupported);
                }
                state.ttbr0 = read_sysreg!(TTBR0_EL2);
                state.tcr = read_sysreg!(TCR_EL2);
                state.mair = read_sysreg!(MAIR_EL2);
                state.sctlr = read_sysreg!(SCTLR_EL2);
                state.cptr = read_sysreg!(CPTR_EL2) & !CPTR_EL2_TFP;
            }
        }
        // Always enable FP/SIMD access in CPACR_EL1 for the current CPU.
        state.cpacr = read_sysreg!(CPACR_EL1) | CPACR_EL1_FPEN_FULL_ACCESS;
        Ok(state)
    }
}

pub(super) fn processor_id() -> u64 {
    read_sysreg!(MPIDR_EL1) & crate::aarch64::psci::MPIDR_AFFINITY_MASK
}

pub(super) fn entry_point() -> Result<NonZeroU64, EfiError> {
    #[cfg(target_os = "uefi")]
    {
        NonZeroU64::new(hardware::patina_arm_ap_start as *const () as u64).ok_or(EfiError::InvalidParameter)
    }
    #[cfg(not(target_os = "uefi"))]
    {
        Err(EfiError::Unsupported)
    }
}

/// Publish code and data for APs to access safely.
///
/// APs start with the MMU disabled. Clean bootstrap code and contexts to the point
/// of coherency so they can be read before translation and caching are enabled.
/// The shared failure record is only accessed by APs after that transition.
pub(super) fn publish(contexts: &[ApContext]) -> Result<(), EfiError> {
    #[cfg(target_os = "uefi")]
    {
        let start = hardware::patina_arm_ap_start as *const () as usize;
        let end = core::ptr::addr_of!(hardware::patina_arm_ap_end) as usize;
        let length = end.checked_sub(start).ok_or(EfiError::InvalidParameter)?;
        flush_data_cache(start as u64, length as u64, CpuFlushType::EfiCpuFlushTypeWriteBack)?;

        flush_data_cache(
            contexts.as_ptr() as u64,
            core::mem::size_of_val(contexts) as u64,
            CpuFlushType::EfiCpuFlushTypeWriteBack,
        )?;
    }
    Ok(())
}

#[cfg(target_os = "uefi")]
pub(super) fn flush_tlb() {
    // SAFETY: Each AP shares the BSP page tables. It invalidates its own cached
    // translations before accessing newly published work or acknowledging sync.
    unsafe {
        match get_current_el() {
            AArch64El::EL2 => core::arch::asm!("dsb ish", "tlbi alle2", "dsb ish", "isb", options(nostack)),
            AArch64El::EL1 => core::arch::asm!("dsb ish", "tlbi vmalle1", "dsb ish", "isb", options(nostack)),
        }
    }
}

pub(super) fn wake() {
    #[cfg(target_os = "uefi")]
    // SAFETY: Completing work/exit publication before SEV ensures an AP that
    // wakes from WFE can observe the updated lifecycle state.
    unsafe {
        core::arch::asm!("dsb ishst", "sev", options(nostack, preserves_flags));
    }
}

#[cfg(target_os = "uefi")]
pub(super) fn idle(state: &core::sync::atomic::AtomicU8) {
    // SAFETY: The first WFE consumes a locally primed event. Rechecking the
    // acquire-loaded state before the second WFE prevents a lost wake-up. Work
    // published after the check sends an event that releases the second WFE.
    unsafe {
        core::arch::asm!("sevl", "wfe", options(nostack, preserves_flags));
        if crate::mp::control::should_wait(state) {
            core::arch::asm!("wfe", options(nostack, preserves_flags));
        }
    }
}

pub(super) fn check_for_failures() {
    assert_ne!(
        FAILURE.state.load(Ordering::Acquire),
        2,
        "AArch64 AP failure: reason {}, MPIDR {:#x}, ESR {:#x}, FAR {:#x}",
        FAILURE.reason.load(Ordering::Relaxed),
        FAILURE.mpidr.load(Ordering::Relaxed),
        FAILURE.esr.load(Ordering::Relaxed),
        FAILURE.far.load(Ordering::Relaxed),
    );
}

#[cfg(target_os = "uefi")]
pub(super) fn fail(reason: FailureReason) -> ! {
    // SAFETY: Called after the AP adopts the BSP translation/cache state.
    // The stack-independent handler publishes the first error and never resumes.
    unsafe { hardware::patina_arm_ap_fail(reason as u64) }
}
