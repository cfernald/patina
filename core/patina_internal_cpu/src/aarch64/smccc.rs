//! Arm Secure Monitor Call Calling Convention (SMCCC) definitions and functions.
//!
//! See the [Arm Management Calling Convention (SMCCC) specification](https://support.arm.com/documentation/den0028/latest)
//! for details on the calling convention definitions and semantics.
//!
//! ## License
//!
//! Copyright (c) Microsoft Corporation.
//!
//! SPDX-License-Identifier: Apache-2.0
//!

/// Platform-selected SMCCC transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conduit {
    /// Secure Monitor Call (SMC) PSCI conduit.
    Smc,
    /// Hypervisor Call (HVC) PSCI conduit.
    Hvc,
}

/// Input and output registers for an `AArch64` SMCCC call.
///
/// x0 is the function ID, and x1 through x17 contain the function arguments.
///
/// The registers returned may not be meaningful for all functions or SMCCC versions.
/// The caller is responsible for interpreting the appropriate registers for the given function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Registers {
    /// X0 through X17. X0 contains the function ID on entry.
    pub x: [u64; 18],
}

impl Registers {
    /// Initializes a function ID in X0 and clears all argument registers.
    pub const fn new(function: u32) -> Self {
        let mut x = [0; 18];
        x[0] = function as u64;
        Self { x }
    }
}

impl Conduit {
    /// Invokes the SMCCC conduit, exchanging the Registers.
    ///
    /// In input, the `registers` contain the function ID in x0 and the arguments in x1 through x17.
    /// On return, the `registers` contain the output values from the SMCCC call.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the selected conduit is available, and that the function and registers usage
    /// is appropriate and conforms to the rust invariants and safety requirements for any memory accessed/stored
    /// by the call.
    #[cfg_attr(coverage, coverage(off))]
    pub(crate) unsafe fn call(self, registers: &mut Registers) -> Result<(), ()> {
        #[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
        {
            macro_rules! invoke {
                ($instruction:literal) => {
                    // SAFETY: The caller guarantees a supported conduit and
                    // function and upholds its memory and execution contracts.
                    unsafe {
                        core::arch::asm!(
                            concat!($instruction, " #0"),
                            inout("x0") registers.x[0],
                            inout("x1") registers.x[1],
                            inout("x2") registers.x[2],
                            inout("x3") registers.x[3],
                            inout("x4") registers.x[4],
                            inout("x5") registers.x[5],
                            inout("x6") registers.x[6],
                            inout("x7") registers.x[7],
                            inout("x8") registers.x[8],
                            inout("x9") registers.x[9],
                            inout("x10") registers.x[10],
                            inout("x11") registers.x[11],
                            inout("x12") registers.x[12],
                            inout("x13") registers.x[13],
                            inout("x14") registers.x[14],
                            inout("x15") registers.x[15],
                            inout("x16") registers.x[16],
                            inout("x17") registers.x[17],
                            clobber_abi("C"),
                            options(nostack), // `nomem` is not used because the call may have memory effects.
                        );
                    }
                };
            }
            match self {
                Self::Smc => invoke!("smc"),
                Self::Hvc => invoke!("hvc"),
            }
            Ok(())
        }
        #[cfg(not(all(target_os = "uefi", target_arch = "aarch64")))]
        {
            let _ = (self, registers);
            Err(())
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage, coverage(off))]
mod tests {
    use super::*;

    #[test]
    fn test_smccc_host_transport_leaves_registers_unchanged() {
        for conduit in [Conduit::Smc, Conduit::Hvc] {
            let mut registers = Registers { x: core::array::from_fn(|index| (index as u64) << 32 | 0xA5) };
            let before = registers;
            assert_eq!(
                // SAFETY: Host builds return Unsupported without executing SMC/HVC.
                unsafe { conduit.call(&mut registers) },
                Err(())
            );
            assert_eq!(registers, before);
        }
    }
}
