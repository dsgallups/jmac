//! The frame cap of wined3d-GL (R30, CCR-0R.2-2; WP-3.9 task 5). D3D8 and D3D9 games default to
//! wined3d-GL (§10.2), and on Sikarugir its GL presents unpaced while the window is occluded or
//! the screen is locked (1,650–4,200 fps windowed [M WP-0R.2, WP-1.7]); on a visible window it is
//! throttled to about the display rate on average but not paced to it (93–120 fps, p50 5.9–12.5
//! ms at 120 Hz, frames down to 2.3 ms [M attended run 1, row 4]). The Mac driver's own vsync is
//! therefore not a cap.
//!
//! **The cap:** a wined3d-GL launch draws through the game's OpenGL path, the first viable step of
//! its OpenGL chain (§10.2: WineMetalGL 3.7.0, whose presentation is Metal-paced: 8.33 ms p50 and
//! p99 at 120 Hz [M S02 §10]). The planner adds that module's prefix links (`opengl32` forwarder
//! and `winemetalgl`, both arches), its `opengl32=n` override and its `WINEDLLPATH` to the launch,
//! so wined3d's `opengl32` calls reach Metal and present at the display's refresh rate (the swap
//! interval the game asks for: D3D's `PresentationInterval`). The measurements behind the choice
//! are in `docs/design/interfaces/wtm-plan.md` "Frame cap".
//!
//! **Opt-out:** a recipe or user `graphics.opengl` chain that starts with `apple-gl` keeps wined3d
//! on Wine's own `opengl32` (no cap). Without WineMetalGL installed (or on a lane that rejects it)
//! there is no cap either, and `frame_cap` says why.

use crate::chain::{self, Accepted};
use crate::route::{ctx_for, installed_runtime};
use wtm_model::{GfxApi, LaunchPlan, Layer, PlanInputs, RendererId};

/// How a launch's frames are paced (`game explain`/`plan` value `graphics.frame_cap`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameCap {
    /// The chosen renderer presents through Metal or Vulkan itself (DXMT, DXVK, wined3d-VK,
    /// vkd3d, …): vsync at the display's refresh rate, plus a cap where the renderer takes one
    /// (§11.4, WP-4.1). `max_fps` is the cap the plan's env carries for that renderer (read back
    /// from the env, so it is what the launch gets): `graphics.max_fps` rounded down to a divisor
    /// of the main display's refresh rate (60 on a 165 Hz panel caps at 55), unless a higher
    /// layer's own `DXMT_CONFIG`/`DXVK_CONFIG` option or `DXVK_FRAME_RATE`/`D3DM_MAX_FPS` value
    /// sets it; `None` when the env carries no cap or the renderer has none of its own.
    Renderer { max_fps: Option<u32> },
    /// wined3d-GL draws through `via` (WineMetalGL), Metal-paced at the display's refresh rate.
    /// `layer` is the OpenGL chain step's (the table's `Global`, or the recipe/user layer).
    MetalPaced { via: RendererId, layer: Layer },
    /// wined3d-GL on Wine's own `opengl32` (Apple GL): no cap. `reason` names the OpenGL step that
    /// won, or why no GL module is viable.
    Uncapped { reason: String },
    /// No renderer (a console program, a tool).
    NotApplicable,
}

impl FrameCap {
    /// The display value of `graphics.frame_cap`: `renderer`, `metal-paced:<id>`, `none`,
    /// `n/a`.
    pub fn key(&self) -> String {
        match self {
            FrameCap::Renderer { .. } => "renderer".into(),
            FrameCap::MetalPaced { via, .. } => format!("metal-paced:{via}"),
            FrameCap::Uncapped { .. } => "none".into(),
            FrameCap::NotApplicable => "n/a".into(),
        }
    }
}

/// The GL module the chosen step draws through (see the module docs).
pub(crate) fn gl_module_for<'a>(
    ctx: &chain::Ctx<'a>,
    chosen: Option<&Accepted<'a>>,
) -> Option<Accepted<'a>> {
    let a = chosen?;
    if !chain::renders_through_opengl(a.spec) {
        return None;
    }
    chain::gl_module(ctx)
}

/// How `plan`'s frames are paced; `inputs` are the plan's own inputs.
pub fn frame_cap(inputs: &PlanInputs, plan: &LaunchPlan) -> FrameCap {
    let Some(choice) = plan.chosen_choice() else {
        return FrameCap::NotApplicable;
    };
    let Some(spec) = inputs
        .catalog
        .renderers
        .iter()
        .find(|r| r.id == choice.renderer)
    else {
        return FrameCap::NotApplicable;
    };
    if !chain::renders_through_opengl(spec) {
        let max_fps =
            crate::env::frame_cap_key(spec).and_then(|k| crate::env::cap_in_env(&plan.env, &k));
        return FrameCap::Renderer { max_fps };
    }
    let Some(rt) = installed_runtime(inputs, &plan.runtime) else {
        return FrameCap::NotApplicable;
    };
    let ctx = ctx_for(inputs, rt);
    let gl = chain::select_api(&ctx, GfxApi::OpenGl);
    match gl.chain.first() {
        Some(a) if a.spec.kind != wtm_model::RendererKind::Builtin && a.root.is_some() => {
            FrameCap::MetalPaced {
                via: a.choice.renderer.clone(),
                layer: a.choice.why.clone(),
            }
        }
        Some(a) => FrameCap::Uncapped {
            reason: format!(
                "the OpenGL chain starts with {} (Wine's own opengl32)",
                a.choice.renderer
            ),
        },
        None => FrameCap::Uncapped {
            reason: match gl.rejected.first() {
                Some(r) => format!(
                    "no OpenGL module is viable ({}: {})",
                    r.renderer,
                    r.reason.key()
                ),
                None => "no OpenGL module is viable".into(),
            },
        },
    }
}
