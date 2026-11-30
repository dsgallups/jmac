//! The canary matrix as T3 Wine cases (ARCHITECTURE §19; MILESTONES WP-1.7 tasks 2, 3, 5, 6):
//! every runnable row of `tests/wine/expectations.toml` (every mapped spike row plus the `new`
//! plan cases and the risk cases merged from `tests/wine/risk.toml`) and every `risk.toml`
//! `[[program]]` case, one test per case, each asserting its verdict and `leaks=0`.
//!
//! `cargo xtask it -- -E 'test(canary_)'` runs the windowed cases; the fullscreen rows need
//! `cargo xtask it --fullscreen` (attended-lite, `docs/ATTENDED_QUEUE.md`). The launcher is the
//! product CLI by default; `WTM_CANARY_LAUNCHER=direct` uses M0's `DevArtifacts` +
//! `DirectWineExec` (see `canary_support`).
//!
//! `canary_matrix_lists_every_case` (no Wine) keeps the list below equal to the matrix, so a
//! regenerated expectations file can never leave a case without a test.

mod canary_support;

macro_rules! canary_cases {
    ($($(#[$attr:meta])* $name:ident => $id:literal,)*) => {
        /// Every case id this file has a test for.
        const CASE_IDS: &[&str] = &[$($id),*];
        $(
            $(#[$attr])*
            #[tokio::test]
            #[cfg(feature = "wine-it")]
            async fn $name() {
                canary_support::run_case($id).await;
            }
        )*
    };
}

canary_cases! {
    // Spike-02 rows the planner produces.
    canary_sik_d3d9_wined3d => "sik-d3d9-wined3d",
    canary_sik_d3d9_wined3d_32 => "sik-d3d9-wined3d-32",
    canary_sik_gl => "sik-gl",
    canary_sik_vk_mvk142 => "sik-vk-mvk142",
    canary_sik_vk_mvk142_32 => "sik-vk-mvk142-32",
    canary_sik_d3d12_vkd3d_mvk142 => "sik-d3d12-vkd3d-mvk142",
    canary_sik_gl_compat => "sik-gl-compat",
    canary_sik_d3d11_dxmt_probe => "sik-d3d11-dxmt-probe",
    canary_sik_d3d11_dxmt => "sik-d3d11-dxmt",
    canary_sik_d3d11_dxmt_nv => "sik-d3d11-dxmt-nv",
    canary_sik_d3d11_dxmt_32 => "sik-d3d11-dxmt-32",
    canary_sik_d3d11_dxmt_32nv => "sik-d3d11-dxmt-32nv",
    canary_sik_d3d11_dxmt_fl10 => "sik-d3d11-dxmt-fl10",
    canary_sik_d3d11_dxmt_blt => "sik-d3d11-dxmt-blt",
    canary_sik_d3d11_dxvkm_probe => "sik-d3d11-dxvkm-probe",
    canary_sik_d3d11_dxvkm => "sik-d3d11-dxvkm",
    canary_sik_d3d11_dxvkm_32 => "sik-d3d11-dxvkm-32",
    canary_sik_d3d9_wined3dvk => "sik-d3d9-wined3dvk",
    canary_sik_d3d9_wined3dvk_32 => "sik-d3d9-wined3dvk-32",
    canary_sik_gl_wmgl => "sik-gl-wmgl",
    canary_sik_gl_wmgl_nv => "sik-gl-wmgl-nv",
    canary_sik_gl_wmgl_46 => "sik-gl-wmgl-46",
    canary_sik_gl_wmgl_32 => "sik-gl-wmgl-32",
    canary_sik_gl_wmgl_32compat => "sik-gl-wmgl-32compat",
    canary_sanity_sik_vk => "sanity-sik-vk",
    // Fullscreen rows: attended-lite (gui lock, unlocked screen), docs/ATTENDED_QUEUE.md row 8.
    #[cfg(feature = "fullscreen")]
    canary_fs_sik_d3d11_dxmt => "fs-sik-d3d11-dxmt",
    #[cfg(feature = "fullscreen")]
    canary_fs_sik_d3d9_wined3dvk => "fs-sik-d3d9-wined3dvk",
    #[cfg(feature = "fullscreen")]
    canary_fs_sik_d3d12_vkd3d => "fs-sik-d3d12-vkd3d",
    #[cfg(feature = "fullscreen")]
    canary_fs_sik_gl_wmgl => "fs-sik-gl-wmgl",
    #[cfg(feature = "fullscreen")]
    canary_fs_sik_vk_mvk142 => "fs-sik-vk-mvk142",
    // Plan cases with no spike row.
    canary_new_sik_d3d12_vkd3d_wine_32 => "new-sik-d3d12-vkd3d-wine-32",
    canary_new_sik_d3d8_wined3d_gl => "new-sik-d3d8-wined3d-gl",
    canary_new_sik_d3d8_wined3d_vk => "new-sik-d3d8-wined3d-vk",
    canary_new_sik_d3d8_wined3d_gl_32 => "new-sik-d3d8-wined3d-gl-32",
    canary_new_sik_d3d8_wined3d_vk_32 => "new-sik-d3d8-wined3d-vk-32",
    canary_new_sik_opengl_apple_gl_32 => "new-sik-opengl-apple-gl-32",
    // Risk regression (task 5): D3D8 shader paths and the D3D9 readback app, GL and VK.
    canary_risk_sik_d3d8_vs_wined3d_gl => "risk-sik-d3d8-vs-wined3d-gl",
    canary_risk_sik_d3d8_vs_wined3d_gl_32 => "risk-sik-d3d8-vs-wined3d-gl-32",
    canary_risk_sik_d3d8_vs_wined3d_vk => "risk-sik-d3d8-vs-wined3d-vk",
    canary_risk_sik_d3d8_vs_wined3d_vk_32 => "risk-sik-d3d8-vs-wined3d-vk-32",
    canary_risk_sik_d3d8_vsps_wined3d_gl => "risk-sik-d3d8-vsps-wined3d-gl",
    canary_risk_sik_d3d8_vsps_wined3d_gl_32 => "risk-sik-d3d8-vsps-wined3d-gl-32",
    canary_risk_sik_d3d8_vsps_wined3d_vk => "risk-sik-d3d8-vsps-wined3d-vk",
    canary_risk_sik_d3d8_vsps_wined3d_vk_32 => "risk-sik-d3d8-vsps-wined3d-vk-32",
    canary_risk_sik_d3d9rb_wined3d_gl => "risk-sik-d3d9rb-wined3d-gl",
    canary_risk_sik_d3d9rb_wined3d_gl_32 => "risk-sik-d3d9rb-wined3d-gl-32",
    canary_risk_sik_d3d9rb_wined3d_vk => "risk-sik-d3d9rb-wined3d-vk",
    canary_risk_sik_d3d9rb_wined3d_vk_32 => "risk-sik-d3d9rb-wined3d-vk-32",
    // --offscreen (task 1).
    canary_risk_sik_d3d11_dxmt_offscreen => "risk-sik-d3d11-dxmt-offscreen",
    canary_risk_sik_vk_mvk142_offscreen => "risk-sik-vk-mvk142-offscreen",
    canary_risk_sik_d3d9_wined3d_gl_offscreen => "risk-sik-d3d9-wined3d-gl-offscreen",
    // Programs (tasks 5 and 6): R7 Media Foundation, R22 .NET, WASAPI.
    canary_risk_sik_mf_mp4 => "risk-sik-mf-mp4",
    canary_risk_sik_mf_wmv => "risk-sik-mf-wmv",
    canary_risk_sik_net_hello => "risk-sik-net-hello",
    canary_risk_sik_audio_wasapi => "risk-sik-audio-wasapi",
}

/// No Wine: the list above is exactly the matrix's runnable cases, and each test name is its id.
#[test]
fn canary_matrix_lists_every_case() {
    let m = canary_support::matrix();
    let mut want: Vec<&str> = m
        .cases
        .iter()
        .filter(|c| c.runnable())
        .map(|c| c.id.as_str())
        .collect();
    want.sort_unstable();
    let mut have: Vec<&str> = CASE_IDS.to_vec();
    have.sort_unstable();
    assert_eq!(have, want, "update canary_cases! in canary_matrix.rs");
    // The compiled-in matrix the product uses is the same text.
    assert_eq!(
        wtm_diag::canary::Matrix::embedded().unwrap(),
        m,
        "rebuild: wtm-diag compiles tests/wine/*.toml in"
    );
}
