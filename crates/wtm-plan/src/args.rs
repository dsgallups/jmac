//! `launch.args` with their placeholders filled (`wtm_compat::placeholder`; contract-changes "M3
//! overnight: small", item 1).
//!
//! `{display.width}` and `{display.height}` become the main display's size (`host.displays[0]`,
//! the main display first) in the units the game sees under the launch's `RetinaMode`
//! (`config.native_feel.retina`, the value the prefix runs with for this launch, §11.4): points
//! with it off, the backing pixels with it on [M S04 §2.1]. A DPI-unaware game under
//! `RetinaMode=y` with `LogPixels` above 96 is shown a virtualised desktop instead (1728x1117 at
//! 192, spike 04 §2.1 row `r-retina-y-lp192-da0`); the planner cannot tell a game's DPI awareness,
//! so a recipe that turns Retina on for such a game should not size its window from these.
//!
//! The same filled list goes into the program (`program.rs`) and into `game explain`'s
//! `launch.args` (`wintomac-core`), so what is shown is what the game gets.

use crate::Error;
use wtm_compat::placeholder::{self, FillError, Values};
use wtm_model::{EffectiveConfig, PlanInputs};

/// The main display's size as this launch's game sees it (see the module docs); `None` without
/// a display (no window-server session) or with a display that reports no size.
pub fn display_size(inputs: &PlanInputs) -> Option<(u32, u32)> {
    let main = inputs.host.displays.first()?;
    let (w, h) = main.windows_size(inputs.config.native_feel.retina.value);
    (w > 0 && h > 0).then_some((w, h))
}

/// Whether `config`'s `launch.args` use a display placeholder (`game explain` then shows
/// `launch.display`).
pub fn uses_display(config: &EffectiveConfig) -> bool {
    config.launch.value.args.iter().any(|a| {
        placeholder::placeholders(a)
            .map(|ps| ps.iter().any(|p| p.needs_display()))
            .unwrap_or(false)
    })
}

/// `config.launch.args` with every placeholder filled: what the program gets after the entry's
/// arguments and the renderer step's `api_switch`.
pub fn launch_args(inputs: &PlanInputs) -> Result<Vec<String>, Error> {
    let values = Values {
        display: display_size(inputs),
    };
    inputs
        .config
        .launch
        .value
        .args
        .iter()
        .map(|a| {
            placeholder::fill(a, &values).map_err(|e| match e {
                FillError::Missing(_) => Error::NoDisplay {
                    arg: a.clone(),
                    why: e.to_string(),
                },
                FillError::Placeholder(_) => Error::Placeholder {
                    arg: a.clone(),
                    why: e.to_string(),
                },
            })
        })
        .collect()
}
