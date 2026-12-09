#
# Entry point for AArch64 processors in PSCI.
#
# This stub will initialize minimal state to be able to execute rust code.
# State is passed in through the CpuState structure provided through x0.
#
# Copyright (c) Microsoft Corporation.
# SPDX-License-Identifier: Apache-2.0
#

.text
.p2align 4
.globl patina_arm_ap_start
patina_arm_ap_start:
    msr daifset, #0xf
    msr spsel, #1
    mov x19, x0
    mrs x1, CurrentEL
    ldr x2, [x19, #{el}]
    cmp x1, x2
    b.ne .Lhalt
    ldr x3, [x19, #{stack}]
    mov sp, x3
    mov x29, xzr
    cmp x1, #8
    b.eq .Lsetup_el2

    # EL1 Setup
    #   x19 = &CpuState
    ldr x3, [x19, #{tcr}]
    msr tcr_el1, x3
    ldr x3, [x19, #{ttbr0}]
    msr ttbr0_el1, x3
    ldr x3, [x19, #{ttbr1}]
    msr ttbr1_el1, x3
    ldr x3, [x19, #{mair}]
    msr mair_el1, x3
    ldr x3, [x19, #{cpacr}]
    msr cpacr_el1, x3
    isb
    tlbi vmalle1
    dsb sy
    isb
    ic iallu
    dsb sy
    isb
    ldr x3, [x19, #{sctlr}]

    # Enable translation and caching, then set up exception vectors
    msr sctlr_el1, x3
    isb
    adr x3, .Lap_vectors
    msr vbar_el1, x3
    isb
    b .Lrust_entry

    # EL2 Setup
    #   x19 = &CpuState
.Lsetup_el2:
    ldr x3, [x19, #{hcr}]
    msr hcr_el2, x3
    isb
    ldr x3, [x19, #{tcr}]
    msr tcr_el2, x3
    ldr x3, [x19, #{ttbr0}]
    msr ttbr0_el2, x3
    ldr x3, [x19, #{mair}]
    msr mair_el2, x3
    ldr x3, [x19, #{cptr}]
    msr cptr_el2, x3
    ldr x3, [x19, #{cpacr}]
    msr cpacr_el1, x3
    isb
    tlbi alle2
    dsb sy
    isb
    ic iallu
    dsb sy
    isb
    ldr x3, [x19, #{sctlr}]

    # Enable translation and caching, then set up exception vectors
    msr sctlr_el2, x3
    isb
    adr x3, .Lap_vectors
    msr vbar_el2, x3
    isb

.Lrust_entry:
    mov x0, x19
    b {main}

#
# AP exception vectors. First entrant will log failure reason to the FAILURE static.
#
.p2align 11
.Lap_vectors:
    .rept 16
    mov x0, #{failure_exception}
    b patina_arm_ap_fail
    .balign 128
    .endr

.globl patina_arm_ap_fail
patina_arm_ap_fail:
    msr daifset, #0xf
    mrs x1, mpidr_el1
    mrs x2, CurrentEL
    cmp x2, #8
    b.eq .Lfailure_el2

    mrs x2, esr_el1
    mrs x3, far_el1
    b .Lrecord_failure

.Lfailure_el2:
    mrs x2, esr_el2
    mrs x3, far_el2

.Lrecord_failure:
    adrp x4, {failure}
    add x4, x4, :lo12:{failure}

    # x2 = ESR
    # x3 = FAR
    # x4 = &FAILURE
.Lclaim_failure:
    # If this is the first exception, claim and log, otherwise jump to halt.
    ldaxr x5, [x4]
    cbnz x5, .Lhalt
    mov x5, #1
    stlxr w6, x5, [x4]
    cbnz w6, .Lclaim_failure
    str x0, [x4, #8]
    str x1, [x4, #16]
    str x2, [x4, #24]
    str x3, [x4, #32]
    mov x5, #2
    stlr x5, [x4]

.Lhalt:
    wfe
    b .Lhalt

.globl patina_arm_ap_end
patina_arm_ap_end:
