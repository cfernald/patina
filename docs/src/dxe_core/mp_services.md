# Multiprocessor Services

Patina implements the UEFI MP Services Protocol by separating UEFI policy from
architecture-specific processor control. DXE Core owns memory, protocol behavior,
and request scheduling. The CPU layer (MP Dispatcher) owns AP startup, architectural state,
and processor control.

```mermaid
flowchart LR
  Caller[UEFI caller] --> Protocol[Protocol Wrapper]
  Protocol --> MP[MP Services]
  MP --> CPU[MP Dispatcher]
  CPU --> APs[Application processors]
  Events --> MP
```

## Platform Integration

Patina MP Services are opt-in. Platforms enable the component by setting `CpuInfo::ENABLE_MP_SERVICES`
to `true`. The default is currently `false`. When enabled, the platform must remove
or disable every other MP Services provider, including `MpDxe`, to prevent conflicting
protocol instances and processor ownership.

## DXE Core

### Components

The MP services implementations are split between the following components.

#### MpServicesComponent

The primary implementation component which consumes the platform's processor handoff,
allocates persistent AP contexts and guarded stacks, initializes architecture support,
creates the MP service, and manages notifications and protocol-level state. Architecture
initialization and AP setup are separate phases: `initialize` allocates resources
that are private to the architecture, while `setup_aps` binds the caller-provided
contexts to processors and starts the APs.

The component also registers lifecycle events:

- Cache-attribute changes synchronize with the APs.
- ReadyToBoot rejects new asynchronous dispatches and waits for pending requests
  to complete or reach their original deadlines.
- ExitBootServices parks all APs.

#### MpServicesProtocolInstaller

A component that will take the `MpServices` as a dependency and will publish the
`EFI_MP_SERVICES_PROTOCOL` as defined by the PI specification.

#### MpBistReporter

This component is responsible for reporting Built-In Self Test (BIST) failures
recorded in `MP_HAND_OFF` to the EFI status code protocol.

### Service

The service owns UEFI processor numbering, processor selection, health state,
timeouts, and synchronization policy. Scheduling is serialized so an AP cannot
be assigned to overlapping requests or architectural synchronization work.

Blocking and non-blocking operations follow the same scheduling and timeout rules.
Non-blocking requests are progressed by a periodic event and notify the caller only
after completion or timeout. A single deadline bounds the complete operation rather
than granting a fresh timeout to each processor.

On x64, an AP that misses a deadline is restarted with INIT-SIPI-SIPI and returned
to its dispatch environment. If that recovery does not complete within its bounded
health window, the AP is marked unhealthy and disabled for future dispatch. A zero
timeout has no deadline and may wait indefinitely.

### Protocol

The protocol layer is intentionally a thin UEFI adapter. It validates ABI inputs,
delegates policy to the service, and translates results back into UEFI status and
output formats. No scheduling or processor-control policy belongs at this boundary.

Switching the BSP is not supported at this time.

On AArch64, forced termination and recovery of timed-out procedures is not yet
implemented. If a dispatch reaches its deadline while an AP is unfinished, the
BSP panics instead of returning `EFI_TIMEOUT` while that AP could still access
caller-owned memory. Successfully completed finite-timeout requests and requests
without a deadline are supported. This restriction applies to blocking and
non-blocking requests alike.

## Architectural Processor Control

The CPU layer (`patina_internal_cpu`) provides a common multiprocessor control
boundary while keeping architecture-specific startup and shutdown mechanisms
private through the `MpDispatcher` trait. It manages AP identity, execution state,
work delivery, and architectural synchronization.

This layer is intended to abstract just the fine-grain management of the processors
and processor management.

### Processor State Machine

Each AP follows a small execution state machine shared by all supported
architectures. The BSP is the only producer of work, and the AP is the only
consumer. This ownership model prevents two requests from running on the same AP
at once.

```mermaid
stateDiagram
  [*] --> NotStarted
  NotStarted --> Idle: AP enters dispatch
  Idle --> Signaled: BSP publishes work
  Signaled --> Running: AP claims work
  Running --> Idle: Procedure returns
  Running --> NotStarted: Reset Interrupt (abort)
  Idle --> SignalExit: BSP requests terminal exit
  SignalExit --> Exited: AP acknowledges exit
  Exited --> [*]
```

Every dispatch receives a new identity when work moves from `Idle` to
`Signaled`. Completion is checked against that identity, preventing a later
dispatch from being mistaken for an earlier one.

A timed-out dispatch resets the AP state to `NotStarted` and restarts the AP using
the architecture-specific recovery mechanism. The abandoned procedure cannot
publish ordinary completion. The restarted processor re-enters the state machine
through the normal `NotStarted` to `Idle` transition. The BSP waits for this
acknowledgement for an architecture-specific recovery period. If the AP does not
reach `Idle` in time, it is marked unhealthy and disabled.

`SignalExit` is the terminal shutdown path. It cancels work that has not yet been
claimed, while a running procedure observes the request after it returns. The AP
then acknowledges the request by moving to `Exited`.

Processor enablement and health are tracked separately from execution state.
Disabling an AP prevents future work but does not interrupt a procedure already
running. A disabled AP becomes eligible again only after its current work has
finished and platform policy explicitly re-enables it.

### Work Items

The `ApWorkItem` struct acts as a safe wrapper for functions and context for
AP execution. This exists because there are some safety guarantees required of
the original caller that are impossible for all relayers to be able to
meaningfully satisfy. Instead the work item provides a struct that can be either
constructed with `unsafe` for EFI-style methods, or safely with rust style methods
with proper lifetime an `send` requirements. All relayers can pass the struct
without any safety requirements.

## X64

On x64, initial AP startup uses the processors inherited from PEI. PEI leaves them
in a known wait loop and provides the information DXE needs to redirect them into
the Patina dispatch environment. Each AP then adopts the required BSP state,
applies the BSP's MTRR configuration, and waits for work from DXE Core. Later
recovery uses INIT-SIPI-SIPI and the same long-mode setup path.

Architecture initialization allocates and prepares resources that do not belong
in the common MP interface:

- One executable bootstrap page below 1 MiB for the SIPI vector.
- A seven-page reserved-memory terminal parking environment.

DXE Core separately allocates one persistent context and guarded stack for each AP.
The x64 setup phase installs each AP's GDT and TSS, publishes the shared exception
IDT and BSP control-register state, captures the BSP MTRRs, and wakes the APs from
their PEI wait loops. An AP is counted as started only after it has applied the MTRR
state and entered the dispatch state machine.

x64 APs will follow the following states in normal execution.

```mermaid
stateDiagram
  state "PEI 64-bit wait loop" as Handoff
  state "Shared x64 setup" as Setup
  state "Dispatch loop" as Dispatch
  state "Wait-for-SIPI (NotStarted)" as WaitForSipi
  state "16-bit Mode" as Bootstrap16
  state "32-bit Mode" as Bootstrap32
  state "Park Pages" as Park

  [*] --> Handoff: PEI starts AP
  Handoff --> Setup: handoff store wake
  Setup --> Dispatch: Setup context (Paging, MTRR, stack, etc)
  Dispatch --> WaitForSipi: INIT
  WaitForSipi --> Bootstrap16: SIPI (x2)
  Bootstrap16 --> Bootstrap32: Setup temporary GDT
  Bootstrap32 --> Setup: Setup 64-bit mode
  Dispatch --> Park: Setup Park Context
  Park
```

### Handoff requirements

MP startup uses the EDK II `MP_HAND_OFF`, `MP_HAND_OFF_CONFIG`, and optionally
`MP_INFORMATION2` HOBs. The handoff must provide:

- A compatible 64-bit AP wait-loop environment.
- A unique and valid identity for every processor, including the BSP.
- Valid wake-up information for each AP.
- Consistent processor information across the supplied records.

EDK2 controls the PEI AP wait loop with `gUefiCpuPkgTokenSpaceGuid.PcdCpuApLoopMode`.
Patina requires a loop that can be woken by a memory write, so suitable settings are:

- `2`, the MWAIT loop, when MONITOR/MWAIT is available.
- `3`, the Run loop.

The default value, `1`, selects the HLT loop and does not provide a usable
store-based handoff. The PEI handoff must also report an execution mode matching
x64 DXE (`WaitLoopExecutionMode` equal to `8`).

Malformed or incompatible handoff data falls back to BSP-only operation. PEI BIST
health is retained and reported through `GetProcessorInfo`.

### INIT-SIPI-SIPI Recovery

x64 timeout recovery performs the architectural INIT-SIPI-SIPI sequence. Before
sending the sequence it will reset the AP state machine and decrement the started
APs to allow the AP to re-initialize as if for the first time.

The SIPI vector points to a position-independent bootstrap in one page below
1 Mb. The bootstrap begins in real mode, installs a temporary GDT, enters
protected mode and then long mode, and transfers to the shared AP setup entry.
The transition requires the BSP root page table to be addressable by 32-bit CR3
so that is can be loaded while still in 32-bit mode without having to build another
page table.

The shared setup entry restores the BSP's EFER, CR0, CR4, and CR3, identifies the
processor by APIC ID, selects its persistent context and stack, and installs its
GDT, TSS, and the shared AP exception IDT. Rust code then reapplies the BSP MTRRs and
enters the normal dispatch loop. Reaching `Ready` acknowledges successful recovery,
otherwise the BSP marks the AP unhealthy and disables it after the bounded recovery
window.

### Architectural Synchronization

The BSP captures its MTRR configuration before initial AP startup. Every AP applies
that configuration before it is counted as started. Cache-attribute-change events
recapture the BSP state and dispatch one mandatory synchronization operation to
every enabled AP. This operation has no timeout: success means all targeted APs
have completed, and setup or application failures are reported through the AP
failure mechanism.

Before invoking each dispatched procedure, an x64 AP reloads CR3 to invalidate its
non-global cached translations. This is done because with Patina's more robust page
table management, there is a significantly higher chance for stale mappings to
cause odd behavior. While the ideal flow would be to interrupt APs to flush the TLB
as-needed, this exceeds the current AP dispatch complexity so flushing before accessing
new memory is a reasonable compromise.

### AP Failure Reporting

AP setup and dispatch failures are not converted into ordinary request timeouts.
The AP publishes the first failure in a shared atomic record containing a reason,
APIC ID, and 64-bit detail value, then halts. The recording sentinel prevents the
BSP from observing partially written diagnostics. BSP polling paths acquire the
published record and panic with the captured context.

The setup exception IDT has dedicated handlers for common exceptions. Other
vectors use a generic exception reason. Page faults report the full `CR2` value,
general-protection and double faults report their hardware error code.

Only the first failure is retained. Once an AP publishes a failure, it disables
interrupts and halts permanently. Exceptions after an AP has entered the terminal
reserved-memory park environment are intentionally ignored and converge directly
on its halt loop.

If the BSP detects an error in any AP either because it failed to initialize or because
or a AP exception, it will panic. Because the nature of the AP exception cannot be
understood programatically, it cannot be determined if it's safe to continue.

### Exit Boot Services State

Before `ExitBootServices`, Patina stops accepting new AP work and requests the
terminal `SignalExit` transition on every AP. An idle AP leaves its dispatch loop
immediately. An AP already running a procedure leaves after that procedure returns.
Each AP then transfers into a position-independent long-mode parking environment
allocated from reserved memory.

The parking environment occupies seven pages aligned to 16 KiB:

- Code page containing the halt loop.
- Data page containing the park configuration, acknowledgement counter,
  minimal GDT, and shared stack top.
- IDT page whose entries converge on a terminal exception halt handler.
- Four pages containing the private four-level page tables.

When the Rust dispatch loop observes `SignalExit`, it calls the non-returning park
entry directly. The entry disables interrupts and transfers to the reserved park
stub, which loads the parking GDT, IDT, stack, and CR3, then increments the
parked-processor counter.

The private page tables map only the parking code, data, and IDT pages, so the AP
no longer depends on any other memory. It clears nonessential register state and
remains in a `HLT` loop. Any exception entering the parking IDT also converges
on a terminal halt loop without using the shared stack.

All APs will share a single stack pointer. This is done because a valid stack is
required to service a NMI, but allocating an entire page for each AP can be wasteful.
Since the data is never actually read back, sharing the pointer ensures that all
exceptions will be able to write to valid memory with only a single page. Since
no code reads the stack, concurrent writes from multiple APs are harmless.

The BSP waits for all APs to increment the parked counter before exiting.

## AArch64

AArch64 uses PSCI 0.2 or newer to start and power off application processors.
Platforms enable `CpuInfo::ENABLE_MP_SERVICES` and remove any competing provider,
including `ArmPsciMpServicesDxe`. On AArch64, `CpuInfo::PSCI_CONDUIT` defaults to
`patina_dxe_core::PsciConduit::Smc`; platforms using a hypervisor-provided PSCI
interface can select `PsciConduit::Hvc` instead. The enum and constant are
AArch64-only. CPU subsystem initialization configures the platform-wide conduit
once, even when MP Services is disabled. A repeated matching selection is allowed;
attempting to change it returns an error. PSCI callers, including the debugger and
AP shutdown path, use the fallible no-argument `Psci::new()` constructor. Calls
before configuration return `PsciError::NotConfigured` rather than choosing a
default conduit implicitly.

The `ARM_CORE_INFO` GUID HOB supplies processor MPIDR affinity values. PSCI does
not enumerate processors, so a missing or invalid inventory prevents MP Services
initialization. HOB parsing normalizes this inventory into the same `MpHandOffInfo`
used for PEI handoffs, with `COLD_START_MODE` (zero) indicating off processors
instead of an inherited wait loop. Wake-up slots and the startup signal value
are unused for cold start. An explicit MP handoff takes precedence over the ARM
inventory; the CPU backend validates that its wait-loop mode is supported.
Processor identities retain all four affinity fields, including
Aff3. BSP processor number remains zero even when its HOB entry is not first.
Optional `MP_INFORMATION2` records supply physical topology; otherwise the
existing unknown-topology representation is used.

Every secondary processor must initially be off. Patina checks this before
starting any AP rather than attempting to take over another provider's live
processors. `CPU_ON` receives an identity-mapped physical bootstrap entry and a
persistent context pointer in `context_id`. The bootstrap configures an exclusive
guarded stack, BSP translation state, FP/SIMD access, and private exception vectors
before entering Rust. EL1 and non-VHE EL2 execution are supported. APs must enter
at the BSP's exception level; a mismatch halts the AP and is detected through
the BSP's startup timeout rather than triggering an exception-level transition.
The bootstrap relies on UEFI's
boot-services execution environment: the BSP MMU is enabled and RAM is identity
mapped. Code and context memory are cleaned to the point of coherency before startup.

APs remain in the shared dispatch loop between procedures. Enable/disable changes
dispatch eligibility, not physical power state. Idle APs use `WFE`; the BSP
completes work or exit publication before issuing `SEV`. The idle path primes the
event register and rechecks the lifecycle state so a wake-up cannot be lost.
They share the BSP page tables and invalidate local TLB entries before each
procedure. Cache-attribute-change
synchronization dispatches mandatory work through that same preparation path.
The translation regime and MAIR layout must remain unchanged after startup.

No Patina exception handler is installed until translation, caching, and the AP
stack are configured. Earlier faults have no shared failure diagnostics; an AP
that does not reach the dispatch loop is detected through the BSP's startup
timeout. After adopting the BSP translation/cache state and stack, the AP installs
vectors that publish the first failure's MPIDR, ESR, and FAR without using a
stack, then halt. BSP polling paths fail stop on that diagnostic record. Startup
failure after a power-on request and unconfirmed shutdown also fail stop rather
than leaving AP execution unaccounted for.

At `ExitBootServices`, Patina rejects further dispatches and requests terminal
exit on every AP, including logically disabled APs. Each AP calls PSCI `CPU_OFF`
after leaving its dispatch loop. The BSP confirms `AFFINITY_INFO` reports every
AP off before returning; a dispatch-loop exit acknowledgement alone does not
permit boot-services memory to be reclaimed.
