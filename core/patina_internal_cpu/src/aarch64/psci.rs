//! Arm Power State Coordination Interface (PSCI) calls.
//!
//! Provides the interface for making PSCI calls to manage processor power states.
//! [`Psci`] implements PSCI operations over the shared SMCCC transport.
//! [`Conduit`] is re-exported for platform configurations that already use this path.
//!
//! See the [Arm PSCI specification](https://developer.arm.com/documentation/den0028/latest) for details.
//!
//! ## License
//!
//! Copyright (c) Microsoft Corporation.
//!
//! SPDX-License-Identifier: Apache-2.0
//!

use core::{convert::Infallible, num::NonZeroU64};
use spin::Once;

pub use super::smccc::Conduit;
use super::smccc::Registers;

const PSCI_VERSION: u32 = 0x8400_0000;
const PSCI_CPU_OFF: u32 = 0x8400_0002;
const PSCI_CPU_ON_AARCH64: u32 = 0xC400_0003;
const PSCI_AFFINITY_INFO_AARCH64: u32 = 0xC400_0004;
const PSCI_SYSTEM_RESET: u32 = 0x8400_0009;

const PSCI_SUCCESS: i32 = 0;
const PSCI_NOT_SUPPORTED: i32 = -1;
const PSCI_INVALID_PARAMETERS: i32 = -2;
const PSCI_DENIED: i32 = -3;
const PSCI_ALREADY_ON: i32 = -4;
const PSCI_ON_PENDING: i32 = -5;
const PSCI_INTERNAL_FAILURE: i32 = -6;
const PSCI_NOT_PRESENT: i32 = -7;
const PSCI_DISABLED: i32 = -8;
const PSCI_INVALID_ADDRESS: i32 = -9;

const PSCI_AFFINITY_STATE_ON: u32 = 0;
const PSCI_AFFINITY_STATE_OFF: u32 = 1;
const PSCI_AFFINITY_STATE_ON_PENDING: u32 = 2;
const PSCI_AFFINITY_LEVEL_CORE: u64 = 0;

static PSCI_CONDUIT: Once<Conduit> = Once::new();

/// Configures the platform-wide PSCI conduit without issuing a firmware call.
///
/// CPU initialization must call this before constructing a [`Psci`] client.
/// Repeating the same configuration is allowed; a different conduit returns
/// [`PsciError::AlreadyConfigured`] without changing the existing selection.
pub fn configure_conduit(conduit: Conduit) -> Result<(), PsciError> {
    configure(&PSCI_CONDUIT, conduit)
}

fn configure(config: &Once<Conduit>, conduit: Conduit) -> Result<(), PsciError> {
    if *config.call_once(|| conduit) == conduit { Ok(()) } else { Err(PsciError::AlreadyConfigured) }
}

/// MPIDR affinity fields accepted by PSCI.
pub const MPIDR_AFFINITY_MASK: u64 = 0x0000_00FF_00FF_FFFF;

/// PSCI client using the platform-selected SMCCC conduit.
///
/// Tests and the `mockall` feature expose `MockPsci` for injecting protocol results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Psci {
    conduit: Conduit,
}

/// Power state reported by PSCI for a single processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AffinityState {
    /// The processor is on.
    On,
    /// The processor is off and can be started with `CPU_ON`.
    Off,
    /// A preceding `CPU_ON` is still in progress.
    OnPending,
}

/// PSCI configuration failure or error returned by platform firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PsciError {
    /// CPU initialization has not configured the platform conduit.
    NotConfigured,
    /// The platform conduit has already been configured differently.
    AlreadyConfigured,
    /// The requested operation is unsupported.
    NotSupported,
    /// A parameter is invalid.
    InvalidParameters,
    /// The operation was denied.
    Denied,
    /// The target processor is already on.
    AlreadyOn,
    /// The target processor is already being powered on.
    OnPending,
    /// The platform encountered an internal failure.
    InternalFailure,
    /// The target is not present.
    NotPresent,
    /// The target is disabled.
    Disabled,
    /// The entry-point address is invalid.
    InvalidAddress,
    /// Firmware returned an unexpected response, including a returning successful
    /// `CPU_OFF` or `SYSTEM_RESET`.
    UnexpectedResponse(i32),
}

fn response_error(value: i32) -> PsciError {
    match value {
        PSCI_NOT_SUPPORTED => PsciError::NotSupported,
        PSCI_INVALID_PARAMETERS => PsciError::InvalidParameters,
        PSCI_DENIED => PsciError::Denied,
        PSCI_ALREADY_ON => PsciError::AlreadyOn,
        PSCI_ON_PENDING => PsciError::OnPending,
        PSCI_INTERNAL_FAILURE => PsciError::InternalFailure,
        PSCI_NOT_PRESENT => PsciError::NotPresent,
        PSCI_DISABLED => PsciError::Disabled,
        PSCI_INVALID_ADDRESS => PsciError::InvalidAddress,
        value => PsciError::UnexpectedResponse(value),
    }
}

fn status(value: u64) -> Result<(), PsciError> {
    match (value as u32).cast_signed() {
        PSCI_SUCCESS => Ok(()),
        value => Err(response_error(value)),
    }
}

fn version(value: u64) -> Result<u32, PsciError> {
    let value = value as u32;
    if value.cast_signed() < PSCI_SUCCESS {
        status(u64::from(value))?;
    }
    Ok(value)
}

fn affinity_state(value: u64) -> Result<AffinityState, PsciError> {
    match value as u32 {
        PSCI_AFFINITY_STATE_ON => Ok(AffinityState::On),
        PSCI_AFFINITY_STATE_OFF => Ok(AffinityState::Off),
        PSCI_AFFINITY_STATE_ON_PENDING => Ok(AffinityState::OnPending),
        value => Err(response_error(value.cast_signed())),
    }
}

impl Psci {
    /// Creates a PSCI client using the platform's configured conduit.
    ///
    /// Returns [`PsciError::NotConfigured`] if [`configure_conduit`] has not been called.
    pub fn new() -> Result<Self, PsciError> {
        let conduit = PSCI_CONDUIT.get().copied().ok_or(PsciError::NotConfigured)?;
        Ok(Self { conduit })
    }
}

#[cfg_attr(any(test, feature = "mockall"), mockall::automock)]
impl Psci {
    /// Returns the PSCI version.
    ///
    /// The major version is in bits 31:16 and minor in bits 15:0.
    pub fn version(&self) -> Result<u32, PsciError> {
        // SAFETY: PSCI_VERSION only queries the platform's PSCI implementation.
        version(unsafe { self.call(PSCI_VERSION, 0, 0, 0)? })
    }

    /// Starts an off processor at a physical `AArch64` entry point.
    ///
    /// `context_id` is delivered in X0 at the entry point.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the entry point is valid and all data consumed from the
    /// processor through the context ID is valid with a static lifetime.
    pub unsafe fn cpu_on(&self, target: u64, entry_point: NonZeroU64, context_id: u64) -> Result<(), PsciError> {
        // SAFETY: The caller owns the target and guarantees a valid, published
        // entry environment whose memory outlives the AP.
        status(unsafe { self.call(PSCI_CPU_ON_AARCH64, target, entry_point.get(), context_id)? })
    }

    /// Powers off the calling processor. Successful calls do not return.
    pub fn cpu_off(&self) -> Result<Infallible, PsciError> {
        // SAFETY: There are no safety requirements for calling PSCI_CPU_OFF.
        let value = unsafe { self.call(PSCI_CPU_OFF, 0, 0, 0)? };
        status(value)?;
        Err(PsciError::UnexpectedResponse(PSCI_SUCCESS))
    }

    /// Resets the system using PSCI `SYSTEM_RESET`. Successful calls do not return.
    ///
    /// Returns an error if the transport is unavailable or firmware returns
    /// instead of resetting the system.
    pub fn system_reset(&self) -> Result<Infallible, PsciError> {
        // SAFETY: SYSTEM_RESET takes no arguments or memory references.
        let value = unsafe { self.call(PSCI_SYSTEM_RESET, 0, 0, 0)? };
        status(value)?;
        Err(PsciError::UnexpectedResponse(PSCI_SUCCESS))
    }

    /// Queries one processor's power state using its MPIDR affinity fields.
    pub fn affinity_info(&self, target: u64) -> Result<AffinityState, PsciError> {
        // SAFETY: AFFINITY_INFO only queries a processor's power state.
        affinity_state(unsafe { self.call(PSCI_AFFINITY_INFO_AARCH64, target, PSCI_AFFINITY_LEVEL_CORE, 0)? })
    }
}

impl Psci {
    unsafe fn call(&self, function: u32, argument1: u64, argument2: u64, argument3: u64) -> Result<u64, PsciError> {
        let mut registers = Registers::new(function);
        registers.x[1] = argument1;
        registers.x[2] = argument2;
        registers.x[3] = argument3;
        // SAFETY: Only PSCI functions with their documented arguments reach
        // this helper. The caller upholds the selected function's contract.
        unsafe { self.conduit.call(&mut registers).map_err(|()| PsciError::NotSupported)? };
        Ok(registers.x[0])
    }
}

#[cfg(test)]
#[cfg_attr(coverage, coverage(off))]
mod tests {
    use super::*;

    #[test]
    fn test_psci_client_requires_platform_configuration() {
        assert_eq!(Psci::new(), Err(PsciError::NotConfigured));
    }

    #[test]
    fn test_psci_configuration_preserves_the_first_conduit() {
        for (conduit, other) in [(Conduit::Smc, Conduit::Hvc), (Conduit::Hvc, Conduit::Smc)] {
            let config = Once::new();
            assert_eq!(configure(&config, conduit), Ok(()));
            assert_eq!(config.get(), Some(&conduit));
            assert_eq!(configure(&config, conduit), Ok(()));
            assert_eq!(configure(&config, other), Err(PsciError::AlreadyConfigured));
            assert_eq!(config.get(), Some(&conduit));
        }
    }

    #[test]
    fn test_psci_status_decodes_all_standard_errors() {
        let errors = [
            PsciError::NotSupported,
            PsciError::InvalidParameters,
            PsciError::Denied,
            PsciError::AlreadyOn,
            PsciError::OnPending,
            PsciError::InternalFailure,
            PsciError::NotPresent,
            PsciError::Disabled,
            PsciError::InvalidAddress,
        ];
        assert_eq!(status(0), Ok(()));
        for (index, error) in errors.into_iter().enumerate() {
            let value = -i32::try_from(index + 1).unwrap();
            assert_eq!(status(u64::from(value.cast_unsigned())), Err(error));
            assert_eq!(status(i64::from(value).cast_unsigned()), Err(error));
        }
        assert_eq!(status(42), Err(PsciError::UnexpectedResponse(42)));
    }

    #[test]
    fn test_psci_version_preserves_major_and_minor() {
        assert_eq!(version(2), Ok(2));
        assert_eq!(version(0x0001_0003), Ok(0x0001_0003));
        assert_eq!(version(u64::from(u32::MAX)), Err(PsciError::NotSupported));
    }

    #[test]
    fn test_psci_affinity_state_distinguishes_pending_startup() {
        assert_eq!(affinity_state(0), Ok(AffinityState::On));
        assert_eq!(affinity_state(1), Ok(AffinityState::Off));
        assert_eq!(affinity_state(2), Ok(AffinityState::OnPending));
        assert_eq!(affinity_state(0xFFFF_FFFF_0000_0002), Ok(AffinityState::OnPending));
        assert_eq!(affinity_state(u64::MAX), Err(PsciError::NotSupported));
        assert_eq!(affinity_state(3), Err(PsciError::UnexpectedResponse(3)));
    }

    #[test]
    fn test_psci_host_calls_are_unsupported() {
        for conduit in [Conduit::Smc, Conduit::Hvc] {
            let psci = Psci { conduit };
            assert_eq!(psci.version(), Err(PsciError::NotSupported));
            assert_eq!(psci.affinity_info(0), Err(PsciError::NotSupported));
            assert_eq!(psci.system_reset(), Err(PsciError::NotSupported));
            // SAFETY: Host calls return Unsupported without accessing hardware.
            unsafe {
                assert_eq!(psci.cpu_on(1, NonZeroU64::new(4).unwrap(), 0), Err(PsciError::NotSupported));
                assert_eq!(psci.cpu_off(), Err(PsciError::NotSupported));
            }
        }
    }
}
