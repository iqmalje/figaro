//! Running programs: listing the ones this user may stop, and stopping them.

use std::collections::BTreeMap;
use std::mem::size_of;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess,
};
use windows::core::PWSTR;

/// A program and all its processes.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    /// The file it runs, such as `zen.exe`.
    pub name: String,
    pub ids: Vec<u32>,
    /// Memory in use, in bytes.
    pub memory: u64,
}

/// A process handle, closed when dropped.
struct Process(HANDLE);

impl Process {
    /// Opens a process, unless this user may not stop it.
    fn open(id: u32) -> Option<Self> {
        let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: no preconditions; the handle is closed on drop.
        unsafe { OpenProcess(access, false, id) }.ok().map(Self)
    }

    /// Memory in use, in bytes.
    fn memory(&self) -> u64 {
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: the handle is open and `counters` has the size passed.
        let _ = unsafe { K32GetProcessMemoryInfo(self.0, &mut counters, size) };
        counters.WorkingSetSize as u64
    }

    /// The name of the file it runs.
    fn name(&self) -> Option<String> {
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let buffer = PWSTR(path.as_mut_ptr());
        // SAFETY: the handle is open and `path` holds `length` units.
        unsafe { QueryFullProcessImageNameW(self.0, PROCESS_NAME_WIN32, buffer, &mut length) }
            .ok()?;
        let path = String::from_utf16_lossy(&path[..length as usize]);
        path.rsplit('\\').next().map(String::from)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: opened by `open`.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The programs this user may stop, except this one, largest first.
pub fn list() -> Vec<Program> {
    let mut programs: BTreeMap<String, Program> = BTreeMap::new();
    for (id, name) in running() {
        if id == std::process::id() {
            continue;
        }
        let Some(process) = Process::open(id) else {
            continue;
        };
        let program = programs
            .entry(name.to_lowercase())
            .or_insert_with(|| Program {
                name,
                ids: Vec::new(),
                memory: 0,
            });
        program.ids.push(id);
        program.memory += process.memory();
    }
    let mut programs: Vec<_> = programs.into_values().collect();
    programs.sort_by_key(|p| std::cmp::Reverse(p.memory));
    programs
}

/// Every process's id and file name.
fn running() -> Vec<(u32, String)> {
    let mut found = Vec::new();
    // SAFETY: `entry` declares its size and outlives the calls; the snapshot is closed.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next.is_ok() {
            let end = entry.szExeFile.iter().position(|c| *c == 0);
            let name = &entry.szExeFile[..end.unwrap_or(entry.szExeFile.len())];
            found.push((entry.th32ProcessID, String::from_utf16_lossy(name)));
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

/// Stops the processes in `ids` that still run `name`. Windows reuses ids, so one listed a while
/// ago may be another program by now.
pub fn stop(name: &str, ids: &[u32]) {
    for process in ids.iter().filter_map(|id| Process::open(*id)) {
        if !process.name().is_some_and(|n| n.eq_ignore_ascii_case(name)) {
            continue;
        }
        // SAFETY: the handle is open with the right to stop it.
        if let Err(e) = unsafe { TerminateProcess(process.0, 1) } {
            tracing::warn!("couldn't stop {name}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn lists_and_stops_only_the_named_program() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let id = child.id();
        let programs = list();
        let ping = programs.iter().find(|p| p.ids.contains(&id)).unwrap();
        assert!(ping.name.eq_ignore_ascii_case("ping.exe") && ping.memory > 0);
        assert!(!programs.iter().any(|p| p.ids.contains(&std::process::id())));

        stop("other.exe", &[id]);
        assert_eq!(child.try_wait().unwrap(), None, "another program's id");
        stop("ping.exe", &[id]);
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }
}
