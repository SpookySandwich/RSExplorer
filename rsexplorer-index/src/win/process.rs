//! The calling process and its threads.

use crate::num;
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadInformation, THREAD_POWER_THROTTLING_CURRENT_VERSION,
    THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, ThreadPowerThrottling,
};

/// Has Windows look for libraries in its own folder alone from now on, not beside the executable, where anyone can
/// put one while the program isn't installed for all users. build.rs does the same for the libraries that are loaded
/// before this runs.
pub(crate) fn load_only_from_system() {
    // It fails only for flags that Windows doesn't know, and it has known this one since Windows 8.
    // SAFETY: the call takes a number.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Asks Windows to run the calling thread at high quality of service, as it does for a focused app.
///
/// A service's threads otherwise run at utility quality of service, which Windows confines to the efficient cores
/// of a hybrid processor. Meant for the threads that answer the program and the pool they search with, which also
/// reads a drive's records when the whole drive is read.
/// Threads that follow the change journal keep Windows' default. Windows before 10 version 1709 lacks this
/// setting and refuses it, which changes nothing.
pub(crate) fn high_qos() {
    // Request full execution speed, with no power throttling.
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    let size = num::size_u32::<THREAD_POWER_THROTTLING_STATE>();
    // SAFETY: the thread's own pseudo-handle, and `state` a local passed with its own size.
    let _ = unsafe {
        SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const state).cast(),
            size,
        )
    };
}

/// Has Windows take back the memory that this process has freed.
pub(crate) fn give_back() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    use windows::Win32::System::SystemServices::HEAP_OPTIMIZE_RESOURCES_INFORMATION;
    let optimize = HEAP_OPTIMIZE_RESOURCES_INFORMATION { Version: 1, Flags: 0 };
    // SAFETY: `optimize` is a local passed with its own size, and without a heap the call is about all of the process's.
    let _ = unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some((&raw const optimize).cast()),
            size_of::<HEAP_OPTIMIZE_RESOURCES_INFORMATION>(),
        )
    };
}

/// The memory that this process has for itself now, and the most it had, in bytes.
#[cfg(test)]
pub(crate) fn private_bytes() -> (usize, usize) {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = num::size_u32::<PROCESS_MEMORY_COUNTERS>();
    // SAFETY: the process's own pseudo-handle, and `counters` a local passed with its own size.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, size) }.expect("Windows counts memory");
    (counters.PagefileUsage, counters.PeakPagefileUsage)
}
