use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use orca_platform::fs::PathPolicy;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ, GetLastError, HANDLE,
    HLOCAL, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, SET_ACCESS, SetEntriesInAclW,
    SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, AddAce, AdjustTokenPrivileges,
    CopySid, CreateRestrictedToken, CreateWellKnownSid, DACL_SECURITY_INFORMATION,
    DISABLE_MAX_PRIVILEGE, DeriveCapabilitySidsFromName, FreeSid, GetAce, GetAclInformation,
    GetLengthSid, GetSecurityDescriptorControl, GetSidIdentifierAuthority, GetTokenInformation,
    INHERITED_ACE, InitializeAcl, IsValidSid, LUA_TOKEN, LookupPrivilegeValueW,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED, SE_PRIVILEGE_ENABLED,
    SECURITY_APP_PACKAGE_AUTHORITY, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_INFORMATION_CLASS, TOKEN_PRIVILEGES, TOKEN_QUERY, TokenDefaultDacl, TokenGroups,
    WRITE_RESTRICTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcessToken, ReleaseMutex, WaitForSingleObject,
};

use crate::{CapabilityStore, SandboxFilesystemMode, WindowsSandboxError, WindowsSandboxPlan};

const SE_FILE_OBJECT: i32 = 1;
const WIN_WORLD_SID: i32 = 1;
const CONTAINER_INHERIT_ACE: u32 = 0x02;
const OBJECT_INHERIT_ACE: u32 = 0x01;
const TOKEN_DEFAULT_DACL_CLASS: TOKEN_INFORMATION_CLASS = TokenDefaultDacl;
const SE_GROUP_LOGON_ID: u32 = 0xc000_0000;
/// The AppContainer profile whose package SID every AppContainer plan runs
/// as. Its access entries are for reading only: each plan writes through
/// the write capabilities of its own roots.
const PROFILE_NAME: &str = "Risso.WindowsSandbox.v2";
/// The start of the capability name an AppContainer plan holds to write one
/// root; the rest names the root.
const WRITE_CAPABILITY_PREFIX: &str = "Risso.WindowsSandbox.Write.";
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_ALLOWED_CALLBACK_ACE_TYPE: u8 = 9;
/// What an AppContainer keeps in a protected metadata folder: reading it.
const PACKAGE_READ_RIGHTS: u32 =
    FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | GENERIC_READ | GENERIC_EXECUTE;

pub struct PreparedSecurity {
    token: OwnedHandle,
    /// The plan's protected folders, held without delete sharing until the
    /// command is done with them.
    held: Vec<orca_platform::fs::VerifiedPath>,
}

pub struct AppContainerSecurity {
    app_sid: LocalSid,
    capability_sids: Vec<LocalSid>,
    /// The plan's protected folders, held without delete sharing until the
    /// command is done with them.
    held: Vec<orca_platform::fs::VerifiedPath>,
}

impl PreparedSecurity {
    pub(super) fn token_handle(&self) -> HANDLE {
        self.token.raw()
    }

    pub(super) fn take_held(&mut self) -> Vec<orca_platform::fs::VerifiedPath> {
        std::mem::take(&mut self.held)
    }
}

impl AppContainerSecurity {
    pub(super) fn app_sid(&self) -> *mut c_void {
        self.app_sid.as_ptr()
    }

    pub(super) fn capability_sids(&self) -> Vec<*mut c_void> {
        self.capability_sids.iter().map(LocalSid::as_ptr).collect()
    }

    pub(super) fn take_held(&mut self) -> Vec<orca_platform::fs::VerifiedPath> {
        std::mem::take(&mut self.held)
    }
}

pub fn prepare_security(
    plan: &WindowsSandboxPlan,
    capabilities: &CapabilityStore,
) -> Result<PreparedSecurity, WindowsSandboxError> {
    if !plan.network_access {
        return Err(WindowsSandboxError::InvalidPolicy(
            "Windows capability tokens do not enforce network isolation; use the native WFP/AppContainer backend"
                .to_string(),
        ));
    }
    if matches!(
        plan.mode,
        SandboxFilesystemMode::ReadOnly {
            allow_global_read: false
        }
    ) {
        return Err(WindowsSandboxError::InvalidPolicy(
            "restricted Windows reads require the native AppContainer/elevated backend".to_string(),
        ));
    }

    let mut sid_strings = Vec::new();
    let mut sid_roots = Vec::new();
    if matches!(plan.mode, SandboxFilesystemMode::ReadOnly { .. }) {
        sid_strings.push(capabilities.read_only_sid()?);
    }
    for root in &plan.writable_roots {
        let sid = capabilities.write_sid(root)?;
        if !sid_strings.contains(&sid) {
            sid_strings.push(sid.clone());
        }
        sid_roots.push((root, sid));
    }
    if sid_strings.is_empty() {
        return Err(WindowsSandboxError::InvalidPolicy(
            "Windows sandbox requires at least one capability SID".to_string(),
        ));
    }

    let sids = sid_strings
        .iter()
        .map(|sid| LocalSid::from_string(sid))
        .collect::<Result<Vec<_>, _>>()?;
    let sid_ptrs = sids.iter().map(LocalSid::as_ptr).collect::<Vec<_>>();

    let writable_sids = sid_roots
        .iter()
        .map(|(_, sid)| LocalSid::from_string(sid))
        .collect::<Result<Vec<_>, _>>()?;
    let writable_acl_sids = sid_roots
        .iter()
        .zip(&writable_sids)
        .map(|((root, _), sid)| (root.as_path(), sid.as_ptr()))
        .collect::<Vec<_>>();
    apply_plan_acls(plan, &sid_ptrs, &writable_acl_sids)?;
    let held = hold_denied_roots(plan)?;

    let token = create_restricted_token(&sid_ptrs)?;
    Ok(PreparedSecurity { token, held })
}

/// The security of an AppContainer command under `plan`. Every plan runs as
/// one package SID, whose access entries only ever allow reading. A plan
/// writes a root through that root's write capability
/// ([`write_capability_sid`]), which the command holds only while the root
/// is one of the plan's writable roots: what an earlier plan was let write
/// stays out of reach of a later one that was not. The plan's protected
/// folders keep no write right for any AppContainer
/// ([`withhold_package_writes`]).
pub fn prepare_appcontainer_security(
    plan: &WindowsSandboxPlan,
) -> Result<AppContainerSecurity, WindowsSandboxError> {
    let app_sid = appcontainer_sid()?;
    let mut capability_sids = if plan.network_access {
        vec![LocalSid::from_string("S-1-15-3-1")?]
    } else {
        Vec::new()
    };
    for root in &plan.readable_roots {
        ensure_acl_entry(
            root,
            app_sid.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            SET_ACCESS,
            true,
        )?;
    }
    for root in &plan.writable_roots {
        let capability = write_capability_sid(root)?;
        ensure_acl_entry(
            root,
            capability.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE,
            SET_ACCESS,
            true,
        )?;
        capability_sids.push(capability);
    }
    for denied in &plan.denied_roots {
        make_denied_root(denied)?;
        withhold_package_writes(denied)?;
    }
    let held = hold_denied_roots(plan)?;
    Ok(AppContainerSecurity {
        app_sid,
        capability_sids,
        held,
    })
}

/// Ensure the stable AppContainer identity exists before the runtime needs to
/// apply a policy-specific ACL. ACLs remain scoped to each spawn plan.
pub fn ensure_appcontainer_profile() -> Result<(), WindowsSandboxError> {
    appcontainer_sid().map(|_| ())
}

fn apply_plan_acls(
    plan: &WindowsSandboxPlan,
    readable_sids: &[*mut c_void],
    writable_sids: &[(&Path, *mut c_void)],
) -> Result<(), WindowsSandboxError> {
    for root in &plan.readable_roots {
        for sid in readable_sids {
            ensure_acl_entry(
                root,
                *sid,
                FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                SET_ACCESS,
                true,
            )?;
        }
    }
    for (root, sid) in writable_sids {
        ensure_acl_entry(
            root,
            *sid,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE,
            SET_ACCESS,
            true,
        )?;
    }
    for denied in &plan.denied_roots {
        make_denied_root(denied)?;
        for sid in readable_sids {
            ensure_acl_entry(
                denied,
                *sid,
                FILE_GENERIC_WRITE | DELETE | FILE_DELETE_CHILD,
                DENY_ACCESS,
                true,
            )?;
        }
    }
    Ok(())
}

fn appcontainer_sid() -> Result<LocalSid, WindowsSandboxError> {
    static PROFILE_REGISTRATION: OnceLock<Mutex<()>> = OnceLock::new();
    let _registration = PROFILE_REGISTRATION
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Other processes make the profile too: Windows fails their calls in
    // odd ways while one is making it, so one makes it at a time.
    let _across_processes = ProfileMutex::acquire()?;

    const ERROR_ALREADY_EXISTS_HRESULT: i32 = 0x8007_00b7_u32 as i32;
    // A profile another process made just before can still fail the call
    // for a moment (ERROR_BAD_ENVIRONMENT, E_UNEXPECTED).
    const ATTEMPTS: u32 = 20;
    let name = wide(PROFILE_NAME);
    let mut sid = std::ptr::null_mut();
    let mut attempt = 0;
    let created = loop {
        attempt += 1;
        let created = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                std::ptr::null(),
                0,
                &mut sid,
            )
        };
        if created >= 0 || created == ERROR_ALREADY_EXISTS_HRESULT || attempt == ATTEMPTS {
            break created;
        }
        if !sid.is_null() {
            unsafe { FreeSid(sid) };
            sid = std::ptr::null_mut();
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    if created >= 0 && !sid.is_null() {
        return Ok(LocalSid::from_appcontainer(sid));
    }
    if created != ERROR_ALREADY_EXISTS_HRESULT {
        if !sid.is_null() {
            unsafe { FreeSid(sid) };
        }
        return Err(WindowsSandboxError::Io(io::Error::other(format!(
            "CreateAppContainerProfile failed with HRESULT {created:#x}"
        ))));
    }

    if !sid.is_null() {
        unsafe { FreeSid(sid) };
    }
    sid = std::ptr::null_mut();
    let derived = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
    if derived >= 0 && !sid.is_null() {
        Ok(LocalSid::from_appcontainer(sid))
    } else {
        Err(WindowsSandboxError::Io(io::Error::other(format!(
            "DeriveAppContainerSidFromAppContainerName failed with HRESULT {derived:#x}"
        ))))
    }
}

/// A mutex named for the AppContainer profile, held by one process at a
/// time while it makes or looks up the profile.
struct ProfileMutex {
    handle: OwnedHandle,
}

impl ProfileMutex {
    fn acquire() -> Result<Self, WindowsSandboxError> {
        const WAIT_ABANDONED: u32 = 0x80;
        const WAIT_OBJECT_0: u32 = 0;
        let name = wide(&format!("Local\\{PROFILE_NAME}.profile"));
        let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(win32("CreateMutexW", unsafe { GetLastError() }));
        }
        let handle = OwnedHandle::new(raw);
        // A process that ended while holding it leaves it abandoned, which
        // hands it over too.
        match unsafe { WaitForSingleObject(handle.raw(), 30_000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self { handle }),
            _ => Err(WindowsSandboxError::InvalidState(
                "another process kept making the Windows sandbox profile".to_string(),
            )),
        }
    }
}

impl Drop for ProfileMutex {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.handle.raw()) };
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The capability SID an AppContainer command holds to write `root`,
/// derived from a name for the root: every plan that may write the root
/// holds the same one, and no other command holds it.
fn write_capability_sid(root: &Path) -> Result<LocalSid, WindowsSandboxError> {
    use sha2::{Digest, Sha256};

    let identity = orca_platform::fs::PathIdentity::windows(&root.to_string_lossy())?;
    let digest = Sha256::digest(identity.storage_key().as_bytes());
    let key: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    derived_capability_sid(&format!("{WRITE_CAPABILITY_PREFIX}{key}"))
}

/// The capability SID Windows derives from the capability name `name`.
fn derived_capability_sid(name: &str) -> Result<LocalSid, WindowsSandboxError> {
    let name = wide(name);
    let mut group_sids: *mut PSID = std::ptr::null_mut();
    let mut group_count = 0u32;
    let mut sids: *mut PSID = std::ptr::null_mut();
    let mut count = 0u32;
    let derived = unsafe {
        DeriveCapabilitySidsFromName(
            name.as_ptr(),
            &mut group_sids,
            &mut group_count,
            &mut sids,
            &mut count,
        )
    };
    if derived == 0 {
        return Err(win32("DeriveCapabilitySidsFromName", unsafe {
            GetLastError()
        }));
    }
    // Each SID and both arrays are the caller's to free.
    let take = |array: *mut PSID, count: u32| -> Vec<*mut c_void> {
        let sids = (0..count as usize)
            .map(|index| unsafe { *array.add(index) })
            .collect();
        free_local(array.cast());
        sids
    };
    for group in take(group_sids, group_count) {
        free_local(group);
    }
    let mut sids = take(sids, count).into_iter();
    let Some(first) = sids.next() else {
        return Err(WindowsSandboxError::InvalidState(
            "Windows derived no capability SID".to_string(),
        ));
    };
    for rest in sids {
        free_local(rest);
    }
    Ok(LocalSid {
        raw: first,
        allocator: SidAllocator::Local,
    })
}

/// Checks that the plan's protected root `denied` exists, making the
/// protected metadata folder (`.git`, `.agents` or `.codex`) where the
/// workspace has none, so that it is protected before a command starts.
fn make_denied_root(denied: &Path) -> Result<(), WindowsSandboxError> {
    if denied.exists() {
        return Ok(());
    }
    if !is_protected_metadata_root(denied) {
        return Err(WindowsSandboxError::InvalidPolicy(format!(
            "denied root does not exist: {}",
            denied.display()
        )));
    }
    create_metadata_placeholder(denied)
}

/// Opens each of the plan's protected roots without delete sharing: while
/// the handles are open, neither a command nor anything else renames or
/// removes them, and so none is swapped for one made without their access
/// entries. What is inside stays as the entries leave it.
fn hold_denied_roots(
    plan: &WindowsSandboxPlan,
) -> Result<Vec<orca_platform::fs::VerifiedPath>, WindowsSandboxError> {
    // Only `.git`, `.agents` and `.codex`: a file a permission profile
    // denies stays one the person can save by replacing it.
    plan.denied_roots
        .iter()
        .filter(|denied| is_protected_metadata_root(denied))
        .map(|denied| {
            // An open takes part in the sharing check only with data access.
            PathPolicy::windows_sandbox()
                .open_no_follow_held(denied, FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
                .map_err(WindowsSandboxError::from)
        })
        .collect()
}

/// Takes every right but reading from every AppContainer in `path`, a
/// protected metadata folder or file: its access list stops inheriting and
/// keeps the entries it has, with each one that allows an app package (a
/// package or capability SID, which is what an AppContainer's access check
/// matches) cut down to reading. The other entries, the person's among them,
/// are kept as they are, and what is inside inherits the result. Nothing is
/// written when the list already is so.
fn withhold_package_writes(path: &Path) -> Result<(), WindowsSandboxError> {
    let verified = PathPolicy::windows_sandbox()
        .open_no_follow_with_access(path, FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC)?;
    let handle = verified.file().as_raw_handle() as HANDLE;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: *mut c_void = std::ptr::null_mut();
    let code = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(win32("GetSecurityInfo", code));
    }
    let result = withhold_in(handle, dacl, descriptor, path);
    free_local(descriptor);
    result
}

fn withhold_in(
    handle: HANDLE,
    dacl: *mut ACL,
    descriptor: *mut c_void,
    path: &Path,
) -> Result<(), WindowsSandboxError> {
    if dacl.is_null() {
        return Err(WindowsSandboxError::InvalidPolicy(format!(
            "the protected folder {} has no access list",
            path.display()
        )));
    }
    let mut control = 0u16;
    let mut descriptor_revision = 0u32;
    if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut descriptor_revision) }
        == 0
    {
        return Err(win32("GetSecurityDescriptorControl", unsafe {
            GetLastError()
        }));
    }
    let mut changed = control & SE_DACL_PROTECTED == 0;
    let mut kept = Vec::new();
    for mut entry in acl_entries(dacl)? {
        entry[1] &= !(INHERITED_ACE as u8);
        if matches!(
            entry[0],
            ACCESS_ALLOWED_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_ACE_TYPE
        ) && entry.len() >= 8 + 8
            && is_app_package_sid(unsafe { entry.as_mut_ptr().add(8) }.cast())
        {
            let mask = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
            let mut reduced = mask;
            if reduced & GENERIC_ALL != 0 {
                reduced |= GENERIC_READ | GENERIC_EXECUTE;
            }
            reduced &= PACKAGE_READ_RIGHTS;
            if reduced != mask {
                changed = true;
            }
            if reduced == 0 {
                continue;
            }
            entry[4..8].copy_from_slice(&reduced.to_le_bytes());
        }
        kept.push(entry);
    }
    if !changed {
        return Ok(());
    }
    let size = std::mem::size_of::<ACL>() + kept.iter().map(Vec::len).sum::<usize>();
    // An ACL and its entries are DWORD aligned.
    let mut buffer = vec![0u32; size.div_ceil(4)];
    let acl = buffer.as_mut_ptr().cast::<ACL>();
    let revision = u32::from(unsafe { (*dacl).AclRevision });
    if unsafe { InitializeAcl(acl, (buffer.len() * 4) as u32, revision) } == 0 {
        return Err(win32("InitializeAcl", unsafe { GetLastError() }));
    }
    for entry in &kept {
        if unsafe {
            AddAce(
                acl,
                revision,
                u32::MAX,
                entry.as_ptr().cast(),
                entry.len() as u32,
            )
        } == 0
        {
            return Err(win32("AddAce", unsafe { GetLastError() }));
        }
    }
    let code = unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null_mut(),
        )
    };
    if code != ERROR_SUCCESS {
        return Err(win32("SetSecurityInfo", code));
    }
    Ok(())
}

/// A copy of each entry of `dacl`, in order.
fn acl_entries(dacl: *mut ACL) -> Result<Vec<Vec<u8>>, WindowsSandboxError> {
    let mut information = ACL_SIZE_INFORMATION {
        AceCount: 0,
        AclBytesInUse: 0,
        AclBytesFree: 0,
    };
    if unsafe {
        GetAclInformation(
            dacl,
            (&raw mut information).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(win32("GetAclInformation", unsafe { GetLastError() }));
    }
    (0..information.AceCount)
        .map(|index| {
            let mut entry: *mut c_void = std::ptr::null_mut();
            if unsafe { GetAce(dacl, index, &mut entry) } == 0 || entry.is_null() {
                return Err(win32("GetAce", unsafe { GetLastError() }));
            }
            let size = usize::from(unsafe { (*entry.cast::<ACE_HEADER>()).AceSize });
            Ok(unsafe { std::slice::from_raw_parts(entry.cast::<u8>(), size) }.to_vec())
        })
        .collect()
}

/// Whether `sid` is an app package's: a package SID or a capability SID,
/// what an AppContainer's access check matches.
fn is_app_package_sid(sid: PSID) -> bool {
    if unsafe { IsValidSid(sid) } == 0 {
        return false;
    }
    let authority = unsafe { GetSidIdentifierAuthority(sid) };
    !authority.is_null() && unsafe { (*authority).Value } == SECURITY_APP_PACKAGE_AUTHORITY.Value
}

/// Makes the protected metadata folder `path` (`.git`, `.agents` or
/// `.codex`), empty, where the workspace has none, so that its protection is
/// in place before a command starts. Something made at the same path in
/// between is kept; the protection then applies to it, and its opening
/// refuses a link there.
fn create_metadata_placeholder(path: &Path) -> Result<(), WindowsSandboxError> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(WindowsSandboxError::Io(io::Error::new(
            error.kind(),
            format!(
                "cannot make the protected folder {}: {error}",
                path.display()
            ),
        ))),
    }
}

fn is_protected_metadata_root(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                ".git" | ".agents" | ".codex"
            )
        })
}

fn ensure_acl_entry(
    path: &Path,
    sid: *mut c_void,
    permissions: u32,
    mode: i32,
    inherited: bool,
) -> Result<(), WindowsSandboxError> {
    let verified = PathPolicy::windows_sandbox()
        .open_no_follow_with_access(path, FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC)?;
    let handle = verified.file().as_raw_handle() as HANDLE;
    let mut old_dacl: *mut ACL = std::ptr::null_mut();
    let mut security_descriptor: *mut c_void = std::ptr::null_mut();
    let code = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut old_dacl,
            std::ptr::null_mut(),
            &mut security_descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(win32("GetSecurityInfo", code));
    }

    let trustee = EXPLICIT_ACCESS_W {
        grfAccessPermissions: permissions,
        grfAccessMode: mode,
        grfInheritance: if inherited {
            CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE
        } else {
            0
        },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid as *mut u16,
        },
    };
    let mut new_dacl: *mut ACL = std::ptr::null_mut();
    let code = unsafe { SetEntriesInAclW(1, &trustee, old_dacl, &mut new_dacl) };
    if code != ERROR_SUCCESS {
        free_local(security_descriptor);
        return Err(win32("SetEntriesInAclW", code));
    }
    // An access list kept from inheriting (a protected folder's) stays so.
    let mut control = 0u16;
    let mut revision = 0u32;
    let protected =
        unsafe { GetSecurityDescriptorControl(security_descriptor, &mut control, &mut revision) }
            != 0
            && control & SE_DACL_PROTECTED != 0;
    let information = if protected {
        DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION
    } else {
        DACL_SECURITY_INFORMATION
    };
    let code = unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            information,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_dacl,
            std::ptr::null_mut(),
        )
    };
    free_local(new_dacl as *mut c_void);
    free_local(security_descriptor);
    if code != ERROR_SUCCESS {
        return Err(win32("SetSecurityInfo", code));
    }
    Ok(())
}

fn create_restricted_token(sids: &[*mut c_void]) -> Result<OwnedHandle, WindowsSandboxError> {
    let base = open_current_token()?;
    let mut logon_sid = logon_sid(base.raw())?;
    let mut entries = sids
        .iter()
        .map(|sid| SID_AND_ATTRIBUTES {
            Sid: *sid,
            Attributes: 0,
        })
        .collect::<Vec<_>>();
    let mut world = world_sid()?;
    entries.push(SID_AND_ATTRIBUTES {
        Sid: world.as_mut_ptr() as *mut c_void,
        Attributes: 0,
    });
    entries.push(SID_AND_ATTRIBUTES {
        Sid: logon_sid.as_mut_ptr() as *mut c_void,
        Attributes: 0,
    });

    let flags = DISABLE_MAX_PRIVILEGE | LUA_TOKEN | WRITE_RESTRICTED;
    let mut token: HANDLE = std::ptr::null_mut();
    let ok = unsafe {
        CreateRestrictedToken(
            base.raw(),
            flags,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            entries.len() as u32,
            entries.as_ptr(),
            &mut token,
        )
    };
    if ok == 0 {
        return Err(win32("CreateRestrictedToken", unsafe { GetLastError() }));
    }
    let restricted = OwnedHandle::new(token);
    let mut default_sids = sids.to_vec();
    default_sids.push(world.as_mut_ptr() as *mut c_void);
    default_sids.push(logon_sid.as_mut_ptr() as *mut c_void);
    set_default_dacl(restricted.raw(), &default_sids)?;
    enable_change_notify(restricted.raw())?;
    Ok(restricted)
}

fn logon_sid(token: HANDLE) -> Result<Vec<u8>, WindowsSandboxError> {
    let mut size = 0u32;
    unsafe {
        GetTokenInformation(token, TokenGroups, std::ptr::null_mut(), 0, &mut size);
    }
    if size == 0 {
        return Err(win32("GetTokenInformation(TokenGroups)", unsafe {
            GetLastError()
        }));
    }
    let mut groups = vec![0u8; size as usize];
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenGroups,
            groups.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    };
    if ok == 0 {
        return Err(win32("GetTokenInformation(TokenGroups)", unsafe {
            GetLastError()
        }));
    }

    let count = unsafe { std::ptr::read_unaligned(groups.as_ptr().cast::<u32>()) } as usize;
    let after_count = unsafe { groups.as_ptr().add(std::mem::size_of::<u32>()) } as usize;
    let alignment = std::mem::align_of::<SID_AND_ATTRIBUTES>();
    let entries = ((after_count + alignment - 1) & !(alignment - 1)) as *const SID_AND_ATTRIBUTES;
    for index in 0..count {
        let entry = unsafe { std::ptr::read_unaligned(entries.add(index)) };
        if entry.Attributes & SE_GROUP_LOGON_ID != SE_GROUP_LOGON_ID {
            continue;
        }
        let sid_size = unsafe { GetLengthSid(entry.Sid) };
        if sid_size == 0 {
            return Err(win32("GetLengthSid(logon SID)", unsafe { GetLastError() }));
        }
        let mut sid = vec![0u8; sid_size as usize];
        if unsafe { CopySid(sid_size, sid.as_mut_ptr().cast(), entry.Sid) } == 0 {
            return Err(win32("CopySid(logon SID)", unsafe { GetLastError() }));
        }
        return Ok(sid);
    }
    Err(WindowsSandboxError::InvalidPolicy(
        "current Windows token does not expose a logon SID".to_string(),
    ))
}

fn open_current_token() -> Result<OwnedHandle, WindowsSandboxError> {
    let desired = TOKEN_DUPLICATE
        | TOKEN_QUERY
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID
        | TOKEN_ADJUST_PRIVILEGES;
    let mut token: HANDLE = std::ptr::null_mut();
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), desired, &mut token) };
    if ok == 0 {
        return Err(win32("OpenProcessToken", unsafe { GetLastError() }));
    }
    Ok(OwnedHandle::new(token))
}

fn world_sid() -> Result<Vec<u8>, WindowsSandboxError> {
    let mut size = 0u32;
    unsafe {
        CreateWellKnownSid(
            WIN_WORLD_SID,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        );
    }
    let mut sid = vec![0u8; size as usize];
    let ok = unsafe {
        CreateWellKnownSid(
            WIN_WORLD_SID,
            std::ptr::null_mut(),
            sid.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    if ok == 0 {
        return Err(win32("CreateWellKnownSid", unsafe { GetLastError() }));
    }
    sid.truncate(size as usize);
    Ok(sid)
}

fn set_default_dacl(token: HANDLE, sids: &[*mut c_void]) -> Result<(), WindowsSandboxError> {
    let entries = sids
        .iter()
        .map(|sid| EXPLICIT_ACCESS_W {
            grfAccessPermissions: 0x1000_0000,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: 0,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: *sid as *mut u16,
            },
        })
        .collect::<Vec<_>>();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let code = unsafe {
        SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            std::ptr::null_mut(),
            &mut dacl,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(win32("SetEntriesInAclW default DACL", code));
    }
    #[repr(C)]
    struct TokenDefaultDacl {
        default_dacl: *mut ACL,
    }
    let info = TokenDefaultDacl { default_dacl: dacl };
    let ok = unsafe {
        SetTokenInformation(
            token,
            TOKEN_DEFAULT_DACL_CLASS,
            (&info as *const TokenDefaultDacl).cast(),
            std::mem::size_of::<TokenDefaultDacl>() as u32,
        )
    };
    free_local(dacl as *mut c_void);
    if ok == 0 {
        return Err(win32("SetTokenInformation(TokenDefaultDacl)", unsafe {
            GetLastError()
        }));
    }
    Ok(())
}

fn enable_change_notify(token: HANDLE) -> Result<(), WindowsSandboxError> {
    let mut luid = unsafe { std::mem::zeroed() };
    let name = "SeChangeNotifyPrivilege";
    let name = name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let ok = unsafe { LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) };
    if ok == 0 {
        return Err(win32("LookupPrivilegeValueW", unsafe { GetLastError() }));
    }
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [windows_sys::Win32::Security::LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    let ok = unsafe {
        AdjustTokenPrivileges(
            token,
            0,
            &privileges,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(win32("AdjustTokenPrivileges", unsafe { GetLastError() }));
    }
    Ok(())
}

struct LocalSid {
    raw: *mut c_void,
    allocator: SidAllocator,
}

enum SidAllocator {
    Local,
    AppContainer,
}

impl LocalSid {
    fn from_string(value: &str) -> Result<Self, WindowsSandboxError> {
        let value = value
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let mut sid = std::ptr::null_mut();
        let ok = unsafe {
            windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW(
                value.as_ptr(),
                &mut sid,
            )
        };
        if ok == 0 || sid.is_null() {
            return Err(win32("ConvertStringSidToSidW", unsafe { GetLastError() }));
        }
        Ok(Self {
            raw: sid,
            allocator: SidAllocator::Local,
        })
    }

    fn from_appcontainer(raw: *mut c_void) -> Self {
        Self {
            raw,
            allocator: SidAllocator::AppContainer,
        }
    }

    fn as_ptr(&self) -> *mut c_void {
        self.raw
    }
}

impl Drop for LocalSid {
    fn drop(&mut self) {
        match self.allocator {
            SidAllocator::Local => free_local(self.raw),
            SidAllocator::AppContainer if !self.raw.is_null() => unsafe {
                FreeSid(self.raw);
            },
            SidAllocator::AppContainer => {}
        }
    }
}

struct OwnedHandle {
    raw: HANDLE,
}

impl OwnedHandle {
    fn new(raw: HANDLE) -> Self {
        Self { raw }
    }

    fn raw(&self) -> HANDLE {
        self.raw
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { CloseHandle(self.raw) };
        }
    }
}

fn free_local(raw: *mut c_void) {
    if !raw.is_null() {
        unsafe { LocalFree(raw as HLOCAL) };
    }
}

fn win32(operation: &str, code: u32) -> WindowsSandboxError {
    WindowsSandboxError::Io(io::Error::from_raw_os_error(code as i32)).into_context(operation)
}

trait IoContext {
    fn into_context(self, operation: &str) -> WindowsSandboxError;
}

impl IoContext for WindowsSandboxError {
    fn into_context(self, operation: &str) -> WindowsSandboxError {
        match self {
            Self::Io(error) => WindowsSandboxError::Io(io::Error::new(
                error.kind(),
                format!("{operation}: {error}"),
            )),
            other => other,
        }
    }
}
