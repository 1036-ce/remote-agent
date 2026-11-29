/// Names and policy metadata for the tools exposed by Remote Agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolName {
    ListHosts,
    GetHostStatus,
    SshConnect,
    SshExec,
    SshReadFile,
    SshListDir,
    SshUpload,
    SshDownload,
    GetTask,
    CancelTask,
}

impl ToolName {
    /// Every tool in stable discovery order.
    pub const ALL: [Self; 10] = [
        Self::ListHosts,
        Self::GetHostStatus,
        Self::SshConnect,
        Self::SshExec,
        Self::SshReadFile,
        Self::SshListDir,
        Self::SshUpload,
        Self::SshDownload,
        Self::GetTask,
        Self::CancelTask,
    ];

    /// Returns the MCP-visible tool name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ListHosts => "list_hosts",
            Self::GetHostStatus => "get_host_status",
            Self::SshConnect => "ssh_connect",
            Self::SshExec => "ssh_exec",
            Self::SshReadFile => "ssh_read_file",
            Self::SshListDir => "ssh_list_dir",
            Self::SshUpload => "ssh_upload",
            Self::SshDownload => "ssh_download",
            Self::GetTask => "get_task",
            Self::CancelTask => "cancel_task",
        }
    }

    /// Returns whether the tool only observes state.
    #[must_use]
    pub fn read_only(self) -> bool {
        match self {
            Self::ListHosts
            | Self::GetHostStatus
            | Self::SshConnect
            | Self::SshReadFile
            | Self::SshListDir
            | Self::GetTask => true,
            Self::SshExec | Self::SshUpload | Self::SshDownload | Self::CancelTask => false,
        }
    }

    /// Returns whether the tool targets a host.
    #[must_use]
    pub fn requires_host(self) -> bool {
        match self {
            Self::ListHosts | Self::GetTask | Self::CancelTask => false,
            Self::GetHostStatus
            | Self::SshConnect
            | Self::SshExec
            | Self::SshReadFile
            | Self::SshListDir
            | Self::SshUpload
            | Self::SshDownload => true,
        }
    }
}

impl std::fmt::Display for ToolName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_are_unique() {
        let mut names: Vec<_> = ToolName::ALL.iter().map(|tool| tool.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ToolName::ALL.len());
    }

    #[test]
    fn mutation_metadata_is_explicit() {
        assert!(ToolName::SshReadFile.read_only());
        assert!(!ToolName::SshExec.read_only());
        assert!(ToolName::SshExec.requires_host());
        assert!(!ToolName::GetTask.requires_host());
    }
}
