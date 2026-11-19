//! Registered apps, read from the shell's virtual Applications folder.
//!
//! `shell:AppsFolder` is the public view of the same merged catalog the
//! Start menu uses: packaged apps from the package repository plus every
//! shortcut in the per-user and all-users Start Menu `Programs` folders,
//! de-duplicated by AppUserModelID. One enumeration gives the whole list; no
//! registry scanning, folder walking or search indexer is involved.
//!
//! Every function here initialises COM for its own duration, so they can be
//! called from any thread.

use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_Link_TargetParsingPath};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, BHID_EnumItems, IApplicationActivationManager,
    IEnumShellItems, IShellItem, IShellItem2, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST,
    SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHGetIDListFromObject, SIGDN,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Interface, PWSTR, Result, w};

use super::process::Apartment;

/// One registered app, as the shell reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The AppUserModelID, or the shell's parsing name when there is none.
    /// Stable across runs; used to launch the app and to remember choices.
    pub id: String,
    /// The display name, localised.
    pub name: String,
    /// What a shortcut points at: a file path, a URL, or a shell folder
    /// (`::{GUID}`). Empty for packaged apps, which are not shortcuts.
    pub target: String,
    /// The target is a file path that does not exist: the shortcut is left
    /// over from an app that was moved or uninstalled.
    pub target_missing: bool,
}

impl Entry {
    /// A shell parsing name for this entry, usable for icons and launching.
    pub fn parsing_name(&self) -> String {
        if self.id.starts_with("::") {
            // Shell folders such as This PC are their own parsing name.
            self.id.clone()
        } else {
            format!("shell:AppsFolder\\{}", self.id)
        }
    }

    /// Packaged (Store / MSIX) apps have an AUMID of the form `Family!App`.
    pub fn is_packaged(&self) -> bool {
        self.id.contains('!')
    }
}

/// Reads every registered app, unfiltered and in the shell's order.
pub fn load() -> Result<Vec<Entry>> {
    let _apartment = Apartment::enter()?;
    // SAFETY: COM is initialized. Returned interfaces own their references
    // and are dropped before the apartment guard.
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut entries = Vec::new();
        loop {
            let mut batch = [None];
            let mut fetched = 0;
            items.Next(&mut batch, Some(&mut fetched))?;
            let Some(item) = batch[0].take().filter(|_| fetched != 0) else {
                break;
            };
            // A removed or unresolvable registration can fail independently
            // of the rest of the catalog.
            match read_entry(&item) {
                Some(entry) => entries.push(entry),
                None => log::debug!("skipping an unavailable app registration"),
            }
        }
        Ok(entries)
    }
}

/// # Safety
/// COM must be initialized on this thread.
unsafe fn read_entry(item: &IShellItem) -> Option<Entry> {
    let name = display_name(item, SIGDN_NORMALDISPLAY).ok()?;
    let parsing = display_name(item, SIGDN_DESKTOPABSOLUTEPARSING).ok()?;
    if name.is_empty() || parsing.is_empty() {
        return None;
    }
    let item2 = item.cast::<IShellItem2>().ok();
    // SAFETY: GetString returns a COM task string that `owned_string` frees.
    let property = |key| unsafe {
        item2
            .as_ref()
            .and_then(|item| item.GetString(key).ok())
            .and_then(|value| owned_string(value).ok())
            .filter(|value| !value.is_empty())
    };
    let target = property(&PKEY_Link_TargetParsingPath).unwrap_or_default();
    let path = std::path::Path::new(&target);
    Some(Entry {
        id: property(&PKEY_AppUserModel_ID).unwrap_or(parsing),
        name,
        target_missing: path.is_absolute() && !path.exists(),
        target,
    })
}

fn display_name(item: &IShellItem, format: SIGDN) -> Result<String> {
    // SAFETY: GetDisplayName allocates a COM task string. Copy its contents
    // and free the allocation even if UTF-16 conversion fails.
    unsafe { owned_string(item.GetDisplayName(format)?) }
}

fn owned_string(value: PWSTR) -> Result<String> {
    // SAFETY: this helper takes ownership of a COM task string allocated by
    // GetDisplayName or GetString and frees it after copying its contents.
    unsafe {
        let text = value.to_string();
        CoTaskMemFree(Some(value.0.cast()));
        Ok(text?)
    }
}

/// Starts an app. Blocks until the shell has handed it off, which can take a
/// moment, so call it off the UI thread.
pub fn launch(entry: &Entry) -> Result<()> {
    let _apartment = Apartment::enter()?;
    if entry.is_packaged() {
        // SAFETY: initializes the system activation manager in this COM
        // apartment and passes a live, null-terminated package AUMID.
        unsafe {
            let manager: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            manager.ActivateApplication(&HSTRING::from(entry.id.as_str()), w!(""), AO_NONE)?;
        }
        return Ok(());
    }
    // SAFETY: resolve the shell item and invoke its default verb by PIDL.
    // NOASYNC keeps activation alive until this call returns. The PIDL
    // allocation remains live during execution and is freed once.
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(entry.parsing_name()), None)?;
        let pidl = SHGetIDListFromObject(&item)?;
        let mut request = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpIDList: pidl.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let result = ShellExecuteExW(&mut request);
        CoTaskMemFree(Some(pidl.cast()));
        result
    }
}
