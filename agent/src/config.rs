//! The contract between Andril and its agent inside explorer.exe.
//!
//! Before loading the agent, Andril publishes an [`AgentConfig`] in a named
//! block of shared memory. The agent reads it once, does its work, signals
//! [`READY_EVENT`], and undoes everything when [`STOP_EVENT`] is set.
//!
//! This file is compiled into both crates (Andril includes it by path), so
//! the two can never disagree about the layout.

/// The agent DLL's file name, next to andril.exe.
#[allow(dead_code)] // Used by Andril, not by the agent.
pub const DLL_NAME: &str = "andril_agent.dll";
/// Shared memory holding one [`AgentConfig`].
pub const CONFIG_NAME: &str = "Local\\AndrilAgent.Config";
/// Set by the agent once its hooks are in place (or it gave up).
pub const READY_EVENT: &str = "Local\\AndrilAgent.Ready";
/// Created by the agent; set by Andril to make it undo its hooks and unload.
pub const STOP_EVENT: &str = "Local\\AndrilAgent.Stop";

pub const MAGIC: u32 = 0x5244_4E41; // "ANDR"
pub const VERSION: u32 = 1;

/// What the agent needs to know, worked out by Andril from Microsoft's public
/// symbols for the exact build of the DLL Explorer has loaded.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentConfig {
    pub magic: u32,
    pub version: u32,
    /// twinui.pcshell.dll's PE TimeDateStamp and SizeOfImage: the agent
    /// refuses to patch a build other than the one the address was found in.
    pub twinui_timestamp: u32,
    pub twinui_size: u32,
    /// RVA of `XamlLauncher::OnHotkeyInvoke` in twinui.pcshell.dll: where the
    /// Windows key (and Ctrl+Esc) opens Start.
    pub launcher_hotkey_rva: u32,
    pub reserved: u32,
}

/// The name as a null-terminated UTF-16 string, for the Win32 calls.
pub fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(Some(0)).collect()
}
