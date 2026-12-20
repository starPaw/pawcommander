//! Local, SFTP and read-only archive locations. Remote credentials live only in authenticated sessions;
//! saved tabs/bookmarks contain connection coordinates and key paths, never secrets.

mod archive_create;
mod archive_edit;
mod archive_extract;
#[cfg(target_os = "macos")]
mod archive_smb;
mod batch_rename;
#[cfg(target_os = "macos")]
pub(crate) mod card_import;
mod checksum;
#[cfg(target_os = "macos")]
pub(crate) mod collections;
mod compare;
#[cfg(target_os = "macos")]
pub(crate) mod compatible_names;
mod conflict_batch;
mod copy_metadata;
mod cross_move;
#[cfg(target_os = "macos")]
pub(crate) mod document_check;
#[cfg(target_os = "macos")]
pub(crate) mod duplicates;
#[cfg(target_os = "macos")]
mod external_editor;
mod file_compare;
#[cfg(target_os = "macos")]
pub(crate) mod file_templates;
#[cfg(target_os = "macos")]
pub(crate) mod folder_rules;
#[cfg(target_os = "macos")]
mod guarded_directory;
#[cfg(target_os = "macos")]
pub(crate) mod image_exports;
mod listing;
mod location;
#[cfg(target_os = "macos")]
pub(crate) mod multi_copy;
mod mutations;
mod permissions;
#[cfg(target_os = "macos")]
pub(crate) mod photo_sets;
#[cfg(target_os = "macos")]
pub(crate) mod placement;
mod preview;
#[cfg(target_os = "macos")]
pub(crate) mod project_cleanup;
#[cfg(target_os = "macos")]
pub(crate) mod project_templates;
#[cfg(target_os = "macos")]
pub(crate) mod protection;
#[cfg(target_os = "macos")]
pub(crate) mod queue;
mod read_scope;
#[cfg(target_os = "macos")]
pub(crate) mod resume_copy;
mod retry;
pub(crate) mod search;
#[cfg(target_os = "macos")]
pub(crate) mod server_compare;
mod sftp;
#[cfg(target_os = "macos")]
pub(crate) mod sftp_access;
#[cfg(target_os = "macos")]
mod sftp_properties;
#[cfg(target_os = "macos")]
mod smb_output;
mod staged_file;
#[cfg(target_os = "macos")]
mod sync;
#[cfg(target_os = "macos")]
pub(crate) mod sync_event;
mod transfer;
mod undo;
#[cfg(target_os = "macos")]
pub(crate) mod usage;
#[cfg(target_os = "macos")]
pub(crate) mod versions;

use std::fmt;

pub(crate) use archive_create::{archive_file_name, create_archive};
pub(crate) use archive_edit::{edit_archive, ArchiveEdit};
pub(crate) use archive_extract::{extract_archive, ExtractionFailure, ExtractionSummary};
pub(crate) use batch_rename::{BatchRenameOutcome, BatchRenamePreview, BatchRenameRules};
pub(crate) use checksum::{
    checksum_manifest_name, create_checksum_manifest, looks_like_checksum_manifest,
    verify_checksum_manifest, ChecksumVerification,
};
pub(crate) use compare::{compare_folders, Comparison, ComparisonMode, ComparisonStatus};
#[cfg(target_os = "macos")]
pub(crate) use external_editor::{offline_sftp, RemoteEdit, SaveOutcome as RemoteEditSaveOutcome};
pub(crate) use file_compare::{
    compare_files, DiffKind, DiffRow, FileComparison, FileDifference, TextDifference,
};
pub(crate) use listing::read_inline_directory;
pub use listing::{
    read_automatic_directory, read_directory, visit_address_directory, visit_connected_directory,
    visit_directory, FileEntry,
};
pub(crate) use location::JumpHost;
pub use location::{resolve, Endpoint, Location};
pub(crate) use mutations::DeletionFailure;
pub use mutations::{create_directory, trash_entries_with_progress};
#[cfg(test)]
pub use mutations::{rename_entry, trash_entries};
pub(crate) use permissions::{ModeRule, PermissionsPreview, PermissionsReport};
pub(crate) use preview::open_preview_stream;
pub(crate) use preview::preview_data;
#[cfg(target_os = "macos")]
pub(crate) use preview::{cache_media_preview, open_log_stream};
pub(crate) use retry::{
    InspectionBlocker, InspectionFinding, InspectionReport, InspectionRole, RetryTransfer,
};
#[cfg(test)]
pub use sftp::connect;
#[cfg(test)]
pub(crate) use sftp::HostKey;
pub(crate) use sftp::{
    connect_location, AuthRequest, ConnectRequest, ConnectedLocation, ConnectionControl,
    ConnectionPrompt, HostKeyRequest, HostKeyRole, InteractiveAuth,
};
#[cfg(target_os = "macos")]
pub(crate) use sftp_properties::{visit_properties, PropertyEvent};
#[cfg(target_os = "macos")]
pub(crate) use sync::merge;
#[cfg(target_os = "macos")]
pub(crate) use sync::{Exclusions, Reconcile, ReconcileConflict, TwoWayPlan};
#[cfg(target_os = "macos")]
pub(crate) use sync::{SyncChange, SyncPlan, SyncReport};
#[cfg(test)]
pub use transfer::transfer;
pub use transfer::transfer_with_conflicts;
#[cfg(target_os = "macos")]
pub(crate) use transfer::{copy_sftp_for_drop, DropDelivery, PromiseKind};
#[cfg(target_os = "macos")]
pub(crate) use transfer::{
    with_open_file_staging, with_preserved_empty_staging, FILE_STAGING_PAYLOAD,
};
pub(crate) use undo::{rename_with_undo, UndoBatch, UndoOutcome};

#[derive(Debug, Default)]
pub struct TransferSummary {
    pub completed: usize,
    pub skipped: usize,
    pub metadata_warnings: usize,
    pub(crate) move_history_warning: Option<Box<crate::operations::TransferError>>,
    pub cancelled: bool,
    pub remaining: Vec<Location>,
    pub preparing: bool,
}

/// The operation stopped with the work already published and the work still pending.
#[derive(Debug)]
pub struct TransferFailure {
    pub(crate) error: crate::operations::TransferError,
    pub(crate) summary: TransferSummary,
}

#[cfg(target_os = "macos")]
impl TransferFailure {
    pub(crate) fn completed_with_cleanup_warning(&self) -> bool {
        self.summary.completed > 0
            && self.summary.remaining.is_empty()
            && self.error.is_completed_cleanup_warning()
    }
}

impl fmt::Display for TransferFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for TransferFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

pub(crate) const MAX_TREE_DEPTH: usize = 128;

#[cfg(test)]
mod tests;
