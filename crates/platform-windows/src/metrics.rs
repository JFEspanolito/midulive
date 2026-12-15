//! On-demand, read-only measurements of this process and its rendering adapter.
use std::mem::size_of;
use windows::{
    Win32::{
        Foundation::FILETIME,
        Graphics::{Direct3D11::ID3D11Device, Dxgi::*},
        System::{
            ProcessStatus::{
                GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
            },
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    },
    core::Interface,
};

/// A missing value means the OS or driver did not provide the measurement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PerformanceSnapshot {
    /// Total kernel plus user process CPU time, in 100-nanosecond units.
    pub cpu_time_100ns: Option<u64>,
    pub working_set_bytes: Option<u64>,
    pub private_bytes: Option<u64>,
    /// DXGI local-segment current usage for this process on adapter node zero.
    /// On unified-memory hardware this does not imply dedicated VRAM residency.
    pub gpu_local_usage_bytes: Option<u64>,
}

pub(super) fn snapshot(device: &ID3D11Device) -> PerformanceSnapshot {
    let mut snapshot = PerformanceSnapshot::default();
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the pseudo-handle is for the current process and requires no ownership/close.
    // Every output points to initialized stack storage of the expected ABI layout.
    let process = unsafe { GetCurrentProcess() };
    if unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) }.is_ok()
    {
        let ticks =
            |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        snapshot.cpu_time_100ns = Some(ticks(kernel).saturating_add(ticks(user)));
    }
    let mut memory = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: EX extends PROCESS_MEMORY_COUNTERS with compatible prefix; cb supplies
    // the full allocated writable size, and no process outside this application is queried.
    if unsafe {
        GetProcessMemoryInfo(
            process,
            (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            memory.cb,
        )
    }
    .is_ok()
    {
        snapshot.working_set_bytes = Some(memory.WorkingSetSize as u64);
        snapshot.private_bytes = Some(memory.PrivateUsage as u64);
    }
    snapshot.gpu_local_usage_bytes = local_gpu_usage(device);
    snapshot
}

fn local_gpu_usage(device: &ID3D11Device) -> Option<u64> {
    let dxgi: IDXGIDevice = device.cast().ok()?;
    // SAFETY: query the live device's adapter without modifying its state.
    let adapter: IDXGIAdapter3 = unsafe { dxgi.GetAdapter() }.ok()?.cast().ok()?;
    let mut memory = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: node zero belongs to this adapter, and memory is a valid writable descriptor.
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut memory) }
        .ok()?;
    Some(memory.CurrentUsage)
}
