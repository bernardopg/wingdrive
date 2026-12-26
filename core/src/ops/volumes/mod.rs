//! Volume operations module
//!
//! This module provides operations for managing volumes in WingDrive:
//! - Tracking/untracking volumes in libraries
//! - Speed testing volume performance
//! - Choosing the class of a volume
//! - Adding/removing cloud volumes
//! - Listing volumes
//! - Ephemeral indexing entire volumes
//! - Ejecting removable volumes

pub mod add_cloud;
pub mod drives;
pub mod eject;
pub mod index;
pub mod list;
pub mod refresh;
pub mod remove_cloud;
pub mod set_class;
pub mod speed_test;
pub mod track;
pub mod untrack;

pub use add_cloud::{action::VolumeAddCloudAction, VolumeAddCloudOutput};
pub use eject::{VolumeEjectAction, VolumeEjectInput, VolumeEjectOutput};
pub use index::{IndexVolumeAction, IndexVolumeInput, IndexVolumeOutput};
pub use list::{VolumeFilter, VolumeListOutput, VolumeListQuery, VolumeListQueryInput};
pub use refresh::{action::VolumeRefreshAction, VolumeRefreshOutput};
pub use remove_cloud::{action::VolumeRemoveCloudAction, VolumeRemoveCloudOutput};
pub use set_class::{VolumeSetClassAction, VolumeSetClassInput, VolumeSetClassOutput};
pub use speed_test::{action::VolumeSpeedTestAction, VolumeSpeedTestOutput};
pub use track::{action::VolumeTrackAction, VolumeTrackOutput};
pub use untrack::{action::VolumeUntrackAction, VolumeUntrackOutput};

// Register volume indexing action
crate::register_library_action!(index::IndexVolumeAction, "volumes.index");
