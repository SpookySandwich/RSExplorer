//! What the service goes by in Windows.

#![forbid(unsafe_code)]

/// Its name in Windows' list of services, as `sc query` takes it.
#[cfg(feature = "service")]
pub(crate) const SERVICE: &str = "RSExplorerIndex";

/// What Services and Task Manager call it.
#[cfg(feature = "service")]
pub(crate) const DISPLAY_NAME: &str = "RSExplorer search index";

/// Its executable's file name, beside the program and where it is installed.
#[cfg(feature = "service")]
pub(crate) const EXE: &str = "rsexplorer-index.exe";

/// The folder it is installed in, in Program Files, and the one in LocalSystem's local app data that holds its
/// snapshots and log. It is never the program's own: nothing but this service may write there.
#[cfg(feature = "service")]
pub(crate) const FOLDER: &str = "RSExplorer search index";

/// The pipe it answers on, under the prefix where only administrators and SYSTEM can create a pipe, so that nothing
/// else can take the name first. Every version has to answer there with its own version at least, or the program can't
/// tell that the service is an older one.
pub(crate) const PIPE: &str = r"\\.\pipe\ProtectedPrefix\Administrators\rsexplorer-index-v1";

/// The registry key under which the service's installer records who may use it.
pub(crate) const PARAMETERS: &str = r"SYSTEM\CurrentControlSet\Services\RSExplorerIndex\Parameters";

/// Accounts that have enabled Fast search, stored as a list of SIDs.
pub(crate) const ALLOWED_USERS: &str = "AllowedUsers";

/// Those of them that have switched it off since, which takes no approval.
pub(crate) const SWITCHED_OFF: &str = "SwitchedOff";

/// The version of the service that is installed. The first ones, which have no switch, didn't record it.
pub(crate) const INSTALLED_VERSION: &str = "Version";

#[cfg(test)]
#[cfg(feature = "service")]
mod tests {
    #[test]
    fn the_parameters_are_kept_under_the_service_itself() {
        assert!(super::PARAMETERS.contains(&format!(r"\Services\{}\", super::SERVICE)));
    }
}
