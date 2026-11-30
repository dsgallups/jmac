//! "Uninstall jmac" (ARCHITECTURE §8.5, §24).
//!
//! Owner: WP-6.8 (Team Export). M0 stubs (exit 3 in the CLI).

use super::{Services, stub};
use crate::api::{JobIdDto, UninstallOptionsDto, UninstallPreview};
use wtm_model::CoreError;

const OWNER: &str = "WP-6.8";

pub(crate) async fn uninstall_preview(
    _s: &Services,
    _o: UninstallOptionsDto,
) -> Result<UninstallPreview, CoreError> {
    stub!("uninstall --preview")
}

pub(crate) async fn uninstall(
    _s: &Services,
    _o: UninstallOptionsDto,
) -> Result<JobIdDto, CoreError> {
    stub!("uninstall")
}
