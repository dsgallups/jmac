//! `PlanProvenance` hashes: `inputs_hash` over the serialised `PlanInputs`, and
//! `artifact_set_hash` over every artifact a plan can use.

use sha2::{Digest as _, Sha256};
use wtm_model::{ArtifactRef, Digest, PlanInputs};

fn sha256(bytes: &[u8]) -> Digest {
    let out: [u8; 32] = Sha256::digest(bytes).into();
    Digest(out)
}

/// The sha256 of `inputs` serialised as JSON. Every map in `PlanInputs` is ordered (`BTreeMap`,
/// `BTreeSet`, `Vec`), so equal inputs hash equally on every Mac.
pub fn inputs_hash(inputs: &PlanInputs) -> Digest {
    // Serialising these types cannot fail (string keys, no non-finite floats); the `Debug` form
    // is a deterministic fallback should a future type ever refuse.
    let bytes = serde_json::to_vec(inputs).unwrap_or_else(|_| format!("{inputs:?}").into_bytes());
    sha256(&bytes)
}

/// The sha256 over the sorted, de-duplicated `<id>@<version>#<sha256>` lines of `artifacts`
/// (the runtime, its dylib providers, every chain renderer and Vulkan driver, an import). A
/// renderer or runtime update changes it, which is what re-runs the canary probe (§10.6).
pub fn artifact_set_hash<'a>(artifacts: impl IntoIterator<Item = &'a ArtifactRef>) -> Digest {
    let mut lines: Vec<String> = artifacts
        .into_iter()
        .map(|a| format!("{}@{}#{}", a.id, a.version, a.sha256))
        .collect();
    lines.sort_unstable();
    lines.dedup();
    sha256(lines.join("\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aref(id: &str, b: u8) -> ArtifactRef {
        ArtifactRef {
            id: id.parse().unwrap(),
            version: "1".into(),
            sha256: Digest([b; 32]),
        }
    }

    #[test]
    fn artifact_set_hash_ignores_order_and_duplicates() {
        let a = aref("renderer/dxmt-0.80", 1);
        let b = aref("runtime/sikarugir-11.0_1", 2);
        assert_eq!(artifact_set_hash([&a, &b]), artifact_set_hash([&b, &a, &b]));
        assert_ne!(
            artifact_set_hash([&a, &b]),
            artifact_set_hash([&a, &aref("runtime/sikarugir-11.0_1", 3)]),
            "a new build is a new set"
        );
    }
}
