//! `AArch64` CPU implementations.
//!
//! PSCI protocol types are available on every target for shared configuration
//! and host testing. Hardware implementations are only compiled for `AArch64`.
//!
//! ## License
//!
//! Copyright (c) Microsoft Corporation.
//! SPDX-License-Identifier: Apache-2.0

#[cfg_attr(coverage, coverage(off))]
#[cfg(target_arch = "aarch64")]
pub(crate) mod interrupts;
#[cfg(all(target_arch = "aarch64", feature = "alloc"))]
pub(crate) mod mp;
#[cfg(target_arch = "aarch64")]
pub(crate) mod paging;
pub mod psci;
pub(crate) mod smccc;

#[allow(unused)]
#[cfg(target_arch = "aarch64")]
pub use interrupts::{ExceptionContextAArch64 as ExceptionContextArch, InterruptsAarch64 as Interrupts};
#[cfg(all(target_arch = "aarch64", feature = "alloc"))]
pub use mp::{ApContext, MpSupport};
#[cfg(target_arch = "aarch64")]
pub use paging::{
    create_cpu_aarch64_paging as create_cpu_paging, open_active_cpu_aarch64_paging as open_active_cpu_paging,
};
