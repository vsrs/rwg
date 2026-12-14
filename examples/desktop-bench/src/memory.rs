//! Process counters include the host, native libraries and the allocator.
#[cfg(windows)]
pub fn fields() -> String {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    m.cb = size_of_val(&m) as u32;
    // SAFETY: the pseudo handle stays valid for this process. The API accepts
    // the extended structure through its common prefix and the exact byte size.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), m.cb) };
    if ok == 0 {
        super::fail(std::io::Error::last_os_error().to_string());
    }
    format!(
        r#","working_set":{},"private_bytes":{},"peak_working_set":{}"#,
        m.WorkingSetSize, m.PrivateUsage, m.PeakWorkingSetSize
    )
}

#[cfg(not(windows))]
pub fn fields() -> String {
    String::new()
}
