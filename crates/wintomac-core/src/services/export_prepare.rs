//! `export-prepare`: a fresh plan for a linked export's stub at each launch (ARCHITECTURE §15.5).
//!
//! Owner: WP-5.5 (Team Supervisor). M0 stub (exit 3 in the CLI).

use super::{Services, stub};
use crate::api::ExportPrepareReport;
use wtm_model::{CoreError, GameId};

const OWNER: &str = "WP-5.5";

pub(crate) async fn export_prepare(
    _s: &Services,
    _game: GameId,
    _emit: String,
) -> Result<ExportPrepareReport, CoreError> {
    stub!("export-prepare")
}
