//! WP-4.5.2 (G12): the app has copy and an action for every doctor check id the core reports.
//! `app/src/lib/doctoractions.ts` maps each id to a copy key and an action per status, and its
//! vitest case (`recovery.test.ts`) checks that each one that can warn or fail has plain copy in
//! `en.json`; this test checks the other half, that the map lists every id of
//! `wtm_diag::doctor::CHECK_IDS` and the core's own `data_root_depth`, so a new check cannot land
//! without its copy and action.

const DOCTOR_ACTIONS: &str = include_str!("../../../app/src/lib/doctoractions.ts");

#[test]
fn every_doctor_check_id_has_an_entry_in_the_apps_action_map() {
    let start = DOCTOR_ACTIONS
        .find("export const DOCTOR_ACTIONS = {")
        .expect("doctoractions.ts declares DOCTOR_ACTIONS");
    let block = &DOCTOR_ACTIONS[start..];
    let block = &block[..block.find("} satisfies").expect("the map ends")];
    let ids: Vec<&str> = wtm_diag::doctor::CHECK_IDS
        .iter()
        .copied()
        .chain(["data_root_depth"])
        .collect();
    for id in &ids {
        assert!(
            block.contains(&format!("\n  {id}: {{")),
            "app/src/lib/doctoractions.ts has no entry for the doctor check `{id}`"
        );
    }
    // And nothing the core does not report.
    let listed = block
        .lines()
        .filter_map(|l| l.strip_prefix("  ")?.split_once(": {"))
        .map(|(id, _)| id)
        .filter(|id| !id.starts_with('/') && !id.contains(' '));
    for id in listed {
        assert!(
            ids.contains(&id),
            "doctoractions.ts lists `{id}`, which no check reports"
        );
    }
}
