//! Export services: preview, create, list, repair (ARCHITECTURE §15).
//!
//! Owner: WP-5.1 (Team Export). M0 stubs (exit 3 in the CLI).

use super::{Services, stub};
use crate::api::{ExportPreview, ExportRequestDto, ExportView, JobIdDto};
use wtm_model::{CoreError, GameId};

const OWNER: &str = "WP-5.1";

pub(crate) async fn export_preview(
    _s: &Services,
    _id: GameId,
    _r: ExportRequestDto,
) -> Result<ExportPreview, CoreError> {
    stub!("export preview")
}

pub(crate) async fn export_create(
    _s: &Services,
    _id: GameId,
    _r: ExportRequestDto,
) -> Result<JobIdDto, CoreError> {
    stub!("export")
}

pub(crate) async fn exports_list(_s: &Services) -> Result<Vec<ExportView>, CoreError> {
    stub!("exports list")
}

pub(crate) async fn export_repair(
    _s: &Services,
    _bundle_id: String,
) -> Result<JobIdDto, CoreError> {
    stub!("export repair")
}
