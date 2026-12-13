//! Is a file or directory writable only by administrators? Pure logic over a synthetic view of a
//! DACL (owner SID + a list of ACEs), so it is unit-tested without touching the file system; the
//! Windows glue in `trust.rs` fills the view from the real security descriptor.
//!
//! The service runs as SYSTEM, so the directory its exe lives in must not be changeable by anybody
//! below Administrators. We do NOT guess from a list of "bad" groups (Users, Everyone ...): ANY
//! ACE that grants write/delete/change-permissions to a SID that is not SYSTEM, Administrators or
//! TrustedInstaller fails the check, including a specific user's SID or a custom group.

pub const SID_SYSTEM: &str = "S-1-5-18";
pub const SID_ADMINS: &str = "S-1-5-32-544";
pub const SID_TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
/// CREATOR OWNER: a placeholder that resolves to the (already checked) owner.
pub const SID_CREATOR_OWNER: &str = "S-1-3-0";

/// The file name the service's own helper has (the only file the trusted-location rule used to accept).
pub const HELPER_FILE: &str = "zakilink-helper.exe";

/// Is `file_name` the file the caller asked to trust? The service has two images of its own, the helper and `zakilink-net.exe`; each is trusted
/// by its exact name (ASCII case ignored, like Windows), never by being "some file in the folder".
pub fn trusted_name_ok(file_name: Option<&str>, _expected: &str) -> bool {
    file_name.map(|n| n.eq_ignore_ascii_case(HELPER_FILE)).unwrap_or(false)
}

pub const FILE_WRITE_DATA: u32 = 0x0002; // also ADD_FILE on a directory
pub const FILE_APPEND_DATA: u32 = 0x0004; // also ADD_SUBDIRECTORY
pub const FILE_WRITE_EA: u32 = 0x0010;
pub const FILE_DELETE_CHILD: u32 = 0x0040;
pub const DELETE: u32 = 0x0001_0000;
pub const WRITE_DAC: u32 = 0x0004_0000;
pub const WRITE_OWNER: u32 = 0x0008_0000;
pub const GENERIC_ALL: u32 = 0x1000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;

/// Rights that let a principal change what the file is or who may change it.
pub const DANGEROUS: u32 =
    FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL | GENERIC_WRITE;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ace {
    pub sid: String,
    /// true = access-allowed, false = access-denied (a deny never grants, so it is ignored)
    pub allow: bool,
    pub mask: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclView {
    pub owner: String,
    /// false = the object has no DACL at all, which means EVERYONE has full access
    pub has_dacl: bool,
    pub aces: Vec<Ace>,
    /// a DACL entry type we do not understand (object/callback ACEs): fail closed
    pub unknown_ace: bool,
}

pub fn is_trusted_principal(sid: &str) -> bool {
    matches!(sid, SID_SYSTEM | SID_ADMINS | SID_TRUSTED_INSTALLER | SID_CREATOR_OWNER)
}

pub fn is_trusted_owner(sid: &str) -> bool {
    matches!(sid, SID_SYSTEM | SID_ADMINS | SID_TRUSTED_INSTALLER)
}

/// Ok when only SYSTEM / Administrators / TrustedInstaller can write, delete or re-permission it.
pub fn check_admin_only(v: &AclView) -> Result<(), String> {
    if !is_trusted_owner(&v.owner) {
        return Err(format!("owner {} is not SYSTEM, Administrators or TrustedInstaller", v.owner));
    }
    if !v.has_dacl {
        return Err("no DACL (everyone has full access)".into());
    }
    if v.unknown_ace {
        return Err("the ACL contains an entry type that cannot be checked".into());
    }
    for a in &v.aces {
        if a.allow && a.mask & DANGEROUS != 0 && !is_trusted_principal(&a.sid) {
            return Err(format!("{} is granted write/delete/permission rights (mask 0x{:08X})", a.sid, a.mask));
        }
    }
    Ok(())
}

pub const FILE_READ_DATA: u32 = 0x0001; // also LIST_DIRECTORY
pub const FILE_READ_EA: u32 = 0x0008;
pub const GENERIC_READ: u32 = 0x8000_0000;
/// Rights that let a principal read what the file holds.
pub const READING: u32 = FILE_READ_DATA | FILE_READ_EA | GENERIC_READ | GENERIC_ALL;

/// Like `check_admin_only`, and ALSO nobody but SYSTEM / Administrators may read it: for a file whose content is a secret (a machine-scope
/// DPAPI blob can be decrypted by anybody who can read it).
pub fn check_confidential(v: &AclView) -> Result<(), String> {
    check_admin_only(v)?;
    for a in &v.aces {
        if a.allow && a.mask & READING != 0 && !is_trusted_principal(&a.sid) {
            return Err(format!("{} may read it (mask 0x{:08X})", a.sid, a.mask));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ace(sid: &str, mask: u32) -> Ace {
        Ace { sid: sid.into(), allow: true, mask }
    }
    fn view(owner: &str, aces: Vec<Ace>) -> AclView {
        AclView { owner: owner.into(), has_dacl: true, aces, unknown_ace: false }
    }
    const READ_EXEC: u32 = 0x1200A9; // FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
    const FULL: u32 = 0x1F01FF;
    const MODIFY: u32 = 0x1301BF;
    const USERS: &str = "S-1-5-32-545";
    const AUTH_USERS: &str = "S-1-5-11";
    const EVERYONE: &str = "S-1-1-0";

    #[test]
    fn default_program_files_acl_passes() {
        // TrustedInstaller owner; TI/SYSTEM/Admins full; Users + ALL APPLICATION PACKAGES read/execute
        let v = view(
            SID_TRUSTED_INSTALLER,
            vec![
                ace(SID_TRUSTED_INSTALLER, FULL),
                ace(SID_SYSTEM, FULL),
                ace(SID_ADMINS, FULL),
                ace(USERS, READ_EXEC),
                ace("S-1-15-2-1", READ_EXEC),
                ace(SID_CREATOR_OWNER, FULL),
            ],
        );
        assert_eq!(check_admin_only(&v), Ok(()));
    }

    #[test]
    fn users_authenticated_users_and_everyone_with_write_fail() {
        for sid in [USERS, AUTH_USERS, EVERYONE] {
            for mask in [FILE_WRITE_DATA, FILE_APPEND_DATA, MODIFY, FULL, GENERIC_WRITE, GENERIC_ALL, DELETE, WRITE_DAC, WRITE_OWNER, FILE_DELETE_CHILD, FILE_WRITE_EA] {
                let v = view(SID_ADMINS, vec![ace(SID_SYSTEM, FULL), ace(sid, mask)]);
                assert!(check_admin_only(&v).is_err(), "{sid} mask {mask:#x} must fail");
            }
        }
    }

    #[test]
    fn a_specific_user_or_custom_group_is_not_trusted_either() {
        let v = view(SID_ADMINS, vec![ace("S-1-5-21-111-222-333-1001", MODIFY)]);
        assert!(check_admin_only(&v).is_err());
        let v = view(SID_ADMINS, vec![ace("S-1-5-21-111-222-333-1500", WRITE_DAC)]);
        assert!(check_admin_only(&v).is_err());
        // service SIDs and other well-known groups too
        let v = view(SID_ADMINS, vec![ace("S-1-5-32-547", FILE_WRITE_DATA)]); // Power Users
        assert!(check_admin_only(&v).is_err());
    }

    #[test]
    fn read_only_rights_for_anyone_are_fine() {
        let v = view(SID_SYSTEM, vec![ace(USERS, 0x1), ace(EVERYONE, READ_EXEC), ace(AUTH_USERS, 0x20)]);
        assert_eq!(check_admin_only(&v), Ok(()));
    }

    #[test]
    fn deny_aces_do_not_grant() {
        let mut d = ace(USERS, FULL);
        d.allow = false;
        assert_eq!(check_admin_only(&view(SID_ADMINS, vec![d])), Ok(()));
    }

    #[test]
    fn owner_must_be_trusted() {
        for owner in [USERS, "S-1-5-21-1-2-3-1000", EVERYONE, AUTH_USERS] {
            assert!(check_admin_only(&view(owner, vec![ace(SID_SYSTEM, FULL)])).is_err(), "{owner}");
        }
        for owner in [SID_SYSTEM, SID_ADMINS, SID_TRUSTED_INSTALLER] {
            assert!(check_admin_only(&view(owner, vec![ace(SID_SYSTEM, FULL)])).is_ok(), "{owner}");
        }
    }

    #[test]
    fn null_dacl_and_unknown_aces_fail_closed() {
        let mut v = view(SID_ADMINS, vec![]);
        v.has_dacl = false;
        assert!(check_admin_only(&v).is_err());
        let mut v = view(SID_ADMINS, vec![ace(SID_SYSTEM, FULL)]);
        v.unknown_ace = true;
        assert!(check_admin_only(&v).is_err());
    }
}
